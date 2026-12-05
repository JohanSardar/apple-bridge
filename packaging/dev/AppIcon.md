# App icon

`AppIcon.png` is the approved Logo #4, “Minimal Signal Bridge.” A white double-arch ribbon spans an indigo-to-blue squircle. The 1024 × 1024 RGBA master has transparent padding for the macOS icon grid. The website, README and connector pages use resized copies of the full-bleed master.

`AppIcon.icns` was generated on macOS by resizing that 1024 × 1024 PNG with `sips` into an `AppIcon.iconset` with 16, 32, 128, 256 and 512 pixel entries and their `@2x` counterparts, then running:

```sh
iconutil -c icns AppIcon.iconset -o AppIcon.icns
```

Both app and development Helper builds copy it to `Contents/Resources/AppIcon.icns` before signing. `Info.plist` declares `CFBundleIconFile`, and the signed Helper cache includes the icon bytes in its input key.
