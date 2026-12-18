- **abi, chart, desktop, sdk:** a shell's Charts item says where the charts' legends start, so
  a shell that draws over a chart's top-left corner moves the legend below its drawing (#593,
  ADR 0064). `achart_abi::shell::Item::Charts` gains `legend: Option<Point>`, encoded as a
  fourth field (`[1, area, chart or nil, legend: [x, y] or nil]`); a shell built before it must
  be rebuilt. `achart_chart::ChartView` gains `legend_origin` and `set_legend_origin`, and the
  desktop host applies the shell's origin to every chart the item shows.
