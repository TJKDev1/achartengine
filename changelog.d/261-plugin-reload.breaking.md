- **desktop:** `PluginLoaded::result` is `Result<Option<Reloaded>, DesktopError>`: `Ok(None)`
  for a load and `Ok(Some(_))` for a reload. `DesktopError` has a `Reload` variant with the
  `ReloadRefused` reason (#261).
