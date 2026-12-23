# 0101: The wgpu frontend smooths edges with coverage in the mesh

- Status: accepted
- Date: 2026-12-23
- Issue: #913
- Amends: [ADR 0068](0068-lite-web-build.md) (the wgpu frontend now smooths the edges it doesn't
  snap, as Canvas2D does)

## Context

The wgpu frontend filled every pixel whose middle lay inside a triangle and left the others alone.
Edges that ADR 0068 snaps to device pixels came out sharp, and every other edge came out as a
staircase: moving averages, trend lines, and most of all the 16-pixel icons. Quads around the
pieces of a polyline also left a notch at each corner. Canvas2D and `achart-render-cpu` smooth the
same draw lists.

A fix has to leave snapped edges and text as they are, and fit the budgets of
[ADR 0070](0070-performance-budgets.md): 4 ms of CPU time for a frame with 1,000 rows in view and
32 MB for each further chart. A translucent line mustn't get darker where its pieces overlap, and
the triangles of one filled shape mustn't show seams.

## Options

1. **4x multisampling.** The GPU tests four points in each pixel and averages them. The mesh stays
   as it is, and snapped edges and text come out exactly the same. Each edge pixel has only five
   possible shades, so a line that is nearly level still shows steps. The window needs a second
   target of four samples a pixel, 32 MB for a plot of 2,000 by 1,000 device pixels, which is all
   the memory a further chart may take. Joins and translucent overlaps still need work of their
   own.
2. **A fading band along every edge, in the mesh.** Each edge gets extra triangles one pixel wide
   whose alpha falls to 0. Shades are continuous and there is no second target, but a line takes
   two to three times the vertices.
3. **Coverage worked out in the fragment shader.** Each vertex says how far across the line it
   lies, and the shader turns the distance into coverage. A piece of a line stays one quad, half
   a pixel wider on each side. A filled shape has no single width to measure across, so it still
   needs a band along its outline.

## Decision

Option 3 for lines and dots, with option 2's band for fills. Both go through one shader. A smooth
shape doesn't sample the glyph atlas, so its vertices use the two atlas coordinates for something
else: minus half the line's width, and the distance from its middle. A vertex stays 20 bytes.

A prototype of option 1 and the result were drawn beside `achart-render-cpu`: every icon at 16
pixels, and a sheet of moving averages, trend lines, dashes and fills, at scale factors 1, 1.25,
1.5 and 2. The mean difference in a colour channel, from 0 to 255:

| | Before | 4x multisampling | This decision |
|---|---|---|---|
| Icons, over the four scales | 3.1 to 5.4 | 1.6 to 2.9 | 0.5 to 0.9 |
| Lines and fills | 3.3 to 4.2 | 2.7 to 3.3 | 0.3 to 0.4 |

Multisampling gains little there because it leaves the notches and the darker overlaps.

The times below are medians of two runs before and two after, taken in turn on the reference
machine while other builds ran on it. They compare with each other and not with the budgets, which
hold on a quiet machine. A frame is a pan of the native standard chart, up to the submit to the
GPU.

| | Before | This decision |
|---|---|---|
| Frame, 1,000 rows in view | 0.73 to 0.78 ms, 45,696 vertices | 0.78 to 0.79 ms, 45,720 vertices |
| Frame, 100,000 rows | 3.4 to 3.5 ms, 132,000 vertices | 3.9 to 4.2 ms, 161,478 vertices |
| Frame, 1,000,000 rows | 7.9 to 12.2 ms, 148,404 vertices | 9.2 to 10.9 ms, 188,490 vertices |
| Triangles of an area of 8,000 points, 4 to a pixel column | 0.21 ms, 47,994 vertices | 1.9 to 2.6 ms, 148,242 vertices |

A line of moderate turns takes no more vertices than before. The dense views take more because
most of their turns are too tight to share corners. The vertex buffer of the largest frame grows
from 3.0 to 3.8 MB.

A fill takes three times the vertices, for the band, and an area about ten times as long. Finding
the outline with a hash table is 0.3 to 0.5 ms of the 2.2 to 2.6 ms a random area of 8,000 points
takes. Most of the rest is placing the corners and converting them to vertices, which #932 is to
make cheaper.

**Lines.** Where a polyline turns, the quads on both sides share the corners of a miter join, with
Canvas2D's limit of 10, so they neither overlap nor leave a notch. A polyline that ends where it
starts is joined there too, which Canvas2D does only for a closed path. A dash that runs around a
corner bends with it.

Pieces shorter than the corner needs, as in a dense price line, can't share corners. Their quads
overlap, and a wedge fills the outside of the turn. In an opaque colour that doesn't show.

**Fills.** Triangles in one `FillTriangles` that share an edge, corner for corner, are one shape. A
hash table finds the edges that only one triangle has. The corners on that outline move half a
pixel into the shape, in every triangle that has them, and the band runs from there to half a
pixel outside. A shape thinner than a pixel is drawn back to its middle, so it shows about as a
line 1 pixel wide does, as a thin rectangle does.

Two points of an area that share an x, such as the rows at a session's close and at the next open,
give a triangle with no area. It covers nothing, but it stays in the search, because the triangles
to its left and right share an edge with it and not with each other.

**Translucent shapes that overlap themselves** draw in three steps in the same render pass, using
the target's alpha, which is 1 everywhere else, to hold the shape's coverage: set it to 0 around
the shape, raise it to the highest coverage of any triangle, then blend the colour in by it and set
it back to 1. This costs three draw calls and no memory. Every translucent polyline of more than
one piece takes it, with all its dashes at once, because a line may cross itself anywhere and
finding out would cost more. A translucent fill takes it where it is thinner than its bands.

**What stays sharp.** Rectangles, solid rectangle outlines and text draw as before. So do
horizontal and vertical `Segments` and dashes, including their ends: a candle's wick ends on a
whole pixel, as its body does. A polyline's level pieces have sharp sides, because they are
snapped, and ends that fade, which small icons need.

## Consequences

- The two frontends agree more closely, though not to the pixel. A slope's fade is one pixel wide
  measured across the line, where Canvas2D's comes from the area of the pixel covered.
- Two fills with a common edge in separate commands each fade there, and the background shows
  through a little, as in Canvas2D. A shape has to be one command, and its triangles have to share
  whole edges.
- The target needs an alpha channel of 8 bits or more, so the renderer passes over a 10-bit
  surface format with 2 bits of alpha when there is another.
- Nothing may leave the target's alpha below 1 between draw calls. A background colour with an
  alpha below 1 turns opaque around a shape drawn in three steps.
- Segments of one command that cross still add up where they do, as before. Canvas2D draws them
  as one shape.
