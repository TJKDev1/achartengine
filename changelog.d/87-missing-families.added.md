- **desktop, CPU renderer:** `Host::missing_families` lists font families that the themes in use
  ask for but that are neither registered nor installed. `Image::missing_families` lists the
  families an image's text asked for but its font registry lacked (#87).
