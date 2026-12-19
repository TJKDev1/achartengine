- **palette, desktop:** an Ask plan may run a plugin's toggle that the plugin marks undoable and
  plannable, when the plugin is contained and has a node on the chart or an earlier step adds
  one. The step is titled from the plugin's name and the command's title, and the host runs the
  toggle on the plugin's nodes as the user, inside the plan's undo group. Undo, redo and an
  abandon run it again, so one undo still takes the plan back. (#512)
