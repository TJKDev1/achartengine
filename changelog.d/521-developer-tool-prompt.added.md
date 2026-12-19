- **desktop:** `PermissionPrompt::for_developer_tool` opens the prompt for an install a developer
  tool asked for over the control channel. It says so under the heading with the tool's name in
  quotes, cleaned by `ToolName`. It never offers live orders and ignores clicks until
  `set_open_for` reports `DEVELOPER_TOOL_CLICK_DELAY`. `requester` says who asked. (#521)
