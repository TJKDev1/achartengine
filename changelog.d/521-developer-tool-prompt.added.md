- **desktop:** `PermissionPrompt::for_developer_tool` opens the prompt for an install a developer
  tool asked for over the control channel. It says so under the heading, with the tool's name in
  quotes, cut to printable ASCII by `ToolName`. It never offers live orders. Until
  `set_on_screen_for` reports that it has been on screen for `DEVELOPER_TOOL_CLICK_DELAY`, it
  draws its controls disabled, ignores clicks and can't be approved.
  `PermissionPrompt::requester` says who asked. (#521)
