- **desktop:** a developer tool that tried to load a plugin under the id of one of the app's, and
  failed or was refused, had that id linked all the same. Closing the developer channel then
  unloaded the user's own plugin, and a tool could read the logs and settings that are private
  otherwise. The host now keeps who loaded each plugin and goes by that (#1137, ADR 0074).
