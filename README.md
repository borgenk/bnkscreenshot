# BNK Screenshot

[![CI](https://github.com/borgenk/bnkscreenshot/actions/workflows/ci.yml/badge.svg)](https://github.com/borgenk/bnkscreenshot/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/borgenk/bnkscreenshot)](https://github.com/borgenk/bnkscreenshot/releases/latest)

A native Wayland screenshot and annotation tool.

## Requirements

- A Linux desktop running a **Wayland** session
- A compositor that supports **ext_image_copy_capture_manager_v1**,
  **ext_output_image_capture_source_manager_v1** and **zwlr_layer_shell_v1**, plus
  **wp_viewporter** on fractionally scaled outputs
- The libxkbcommon, freetype, fontconfig and zlib libraries

Selecting a window with Ctrl+click also needs a compositor that offers
**bnkscreenshot_window_list_v1**, defined in
[protocol/bnkscreenshot-window-list-v1.xml](protocol/bnkscreenshot-window-list-v1.xml).

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/borgenk/bnkscreenshot/main/install.sh | sh
```

This drops the binary in `~/.local/bin`.

## Usage

Bind `bnkscreenshot` to a hotkey. The screen freezes and a bar at the top lists the keys:
select a region, then mark it up with numbered comments, arrows, lines and text.

- `Ctrl+C` - copies the image
- `Enter` - copies the report with the image, and saves the PNG under your pictures
  directory
- `Esc` - cancels; running `bnkscreenshot` again also closes the overlay
