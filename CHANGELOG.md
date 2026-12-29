# Changelog

Each release lists what was fixed, added and changed. Leave a section empty when there is nothing to report, and the release notes will say so.

## 0.1.2

### Fixed

- Writing to a drive on Windows no longer fails with "The device is not ready" after the old partition table is removed.
- Windows no longer tries to open new partitions while an image is still being written.
- A write that fails briefly is retried before the error is shown.

### Added

### Changed

- Drive names are checked less often, which cuts down on repeated requests to USB drives.

## 0.1.1

### Fixed

### Added

- Each drive shows its USB connection speed.
- A notice when a faster USB port on the computer could speed up writing, with an estimate of how much faster it could be.

### Changed

- Verifying the drive after writing is off by default.

## 0.1.0

### Fixed

### Added

- First release of rustyboot for Windows, macOS and Linux.
- Bootable USB drives from ISO and disk images, including compressed images.
- Windows installation drives with optional setup customization.
- An ISO browser that downloads Windows, Linux and other operating systems.
- Drive formatting, backup, bad block checks and checksums.

### Changed
