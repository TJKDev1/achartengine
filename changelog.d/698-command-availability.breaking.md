- **abi:** `HostRequest` gains `CommandAvailability`, and `InstalledCommand` an `availability`
  field, which Installed encodes as each command's eighth field, after its toggle state (#698)
- **host:** `InvokeError` gains `Unavailable`, which `Bus::invoke` returns for a command its
  plugin reported disabled or hidden when the user starts it (#698)
