# rustyboot

**A fast, native bootable USB creator written in Rust.**

rustyboot is an open-source remake of Rufus. It turns ISO and disk images into bootable USB drives, downloads Windows and Linux images from inside the app, and runs on Windows, macOS and Linux with a clean, modern interface.

No ads. No account. No telemetry.

![rustyboot creating a Windows installation drive](docs/screenshots/dark.png)

## Download

| Platform | Download |
| --- | --- |
| Windows 10/11 (64-bit) | [rustyboot-windows-x64-setup.exe](https://github.com/bolindsey750-arch/rustyboot/releases/latest/download/rustyboot-windows-x64-setup.exe) |
| macOS (Apple Silicon) | [rustyboot-macos-arm64.dmg](https://github.com/bolindsey750-arch/rustyboot/releases/latest/download/rustyboot-macos-arm64.dmg) |
| macOS (Intel) | [rustyboot-macos-x64.dmg](https://github.com/bolindsey750-arch/rustyboot/releases/latest/download/rustyboot-macos-x64.dmg) |
| Linux (Debian, Ubuntu) | [rustyboot-linux-x64.deb](https://github.com/bolindsey750-arch/rustyboot/releases/latest/download/rustyboot-linux-x64.deb) |

On Windows, run the setup file. On macOS, open the `.dmg` and drag rustyboot into Applications. On Linux, open the `.deb` or run `sudo apt install ./rustyboot-linux-x64.deb`. All versions are on the [Releases page](https://github.com/bolindsey750-arch/rustyboot/releases).

## Screenshots

![Browsing and downloading ISOs](docs/screenshots/browse.png)

<img src="docs/screenshots/light.png" alt="Light mode" width="49%"> <img src="docs/screenshots/tools.png" alt="Drive tools" width="49%">

## Features

### Bootable drives
- Writes ISO, IMG, BIN, RAW and fixed VHD images
- Reads compressed images directly: `.gz`, `.xz`, `.zst`, `.bz2` and `.zip`
- Pipelined writing that reads and decompresses while the drive is being written
- Parallel XZ decompression
- Shows each drive's USB connection speed and points out when a faster USB port on your computer would speed up writing
- Optional verification of everything written to the drive, off by default
- Live speed, time remaining and a speed graph

### Windows installation drives
- Builds UEFI-bootable Windows drives on Windows, macOS and Linux
- Splits large `install.wim` files automatically so they fit on FAT32
- GPT or MBR partition scheme and a custom volume label
- Skip the TPM, Secure Boot and RAM requirements
- Skip the online account requirement and privacy questions
- Create a local account, turn off automatic BitLocker and remove bundled extras

### ISO browser
- Download official Windows 10 and Windows 11 ISOs in your language
- More than 30 Linux, server and BSD systems, including Ubuntu, Linux Mint, Fedora, Debian, Arch, Pop!_OS and Proxmox
- Always lists the latest releases from the publishers' own servers
- Multi-connection downloads that can be paused and resumed
- Checks downloads against the publisher's SHA-256 checksum
- Paste a direct link to download any other image
- A library of your downloaded ISOs

### Drive tools
- Format a drive back to FAT32
- Back up a whole drive to an image file
- Bad block and fake capacity check
- MD5, SHA-1, SHA-256 and SHA-512 checksums, computed in parallel

### Safety and interface
- Only removable drives are listed, and the system drive is always hidden
- Confirmation before anything is erased
- Administrator permission is requested only when writing
- Drag and drop images onto the window
- Dark, light and system themes and accent colors
- Portable mode: put an empty file named `portable` next to the executable

## Build from source

Install [Rust](https://rustup.rs), then:

```sh
git clone https://github.com/bolindsey750-arch/rustyboot
cd rustyboot
cargo build --release
```

The binary is `target/release/rustyboot` (`rustyboot.exe` on Windows).

On Linux you may need GTK and OpenGL development packages:

```sh
sudo apt install libgtk-3-dev libxkbcommon-dev libgl1-mesa-dev
```

## Tests

```sh
cargo test --workspace
```

## Project layout

- `crates/rb-core`: drive access, image readers, FAT32 builder, write pipeline and ISO catalog
- `crates/rb-app`: desktop interface

## Credits

rustyboot is based on the work of [Rufus](https://github.com/pbatard/rufus) by Pete Batard and contributors. Windows ISO downloads follow [Fido](https://github.com/pbatard/Fido). The interface is inspired by [rustyfiles](https://github.com/gelenmedya/rustyfiles). Icons are from [Lucide](https://lucide.dev) ([license](LICENSE-LUCIDE)).

rustyboot is an independent project and is not affiliated with Rufus.

## License

[GPL-3.0](LICENSE)
