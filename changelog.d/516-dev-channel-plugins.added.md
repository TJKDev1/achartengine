- **desktop:** the developer channel links plugins: `plugins.load` installs a `.wasm` at an
  absolute path in the dev folder's `plugins` folder and loads it, `plugins.reload` installs it
  again from that path and reloads it, and `plugins.unload` removes it. A plugin that asks for
  permissions waits for the user: the app gets the prompt in
  `MultiWindowApp::developer_tool_prompt` and answers with `Host::answer_dev_prompt`, and another
  load meanwhile gets `busy`. Closing the channel unloads every linked plugin (#516, ADR 0074).
- **desktop:** `commands.run` runs a command of a plugin that isn't sensitive or a shell,
  marked `InvokedBy::DeveloperTool` (#516, #520).
