# ENVI NSIS Installer

Minimal per-user Windows installer (`RequestExecutionLevel user`, 1 click to install, auto-closes when finished and launches `envi.exe`).

## Custom Background Image
Place a `.bmp` image at `installer/bg.bmp` **or** pass it explicitly on the command line:

```powershell
makensis /DBG_IMAGE="D:\path\to\background.bmp" installer\envi.nsi
```

If no background image is provided, the installer builds cleanly without one.

## Build
```powershell
# 1. Install NSIS (if not already installed)
scoop install nsis

# 2. Build release binary
cargo build --release --bin envi

# 3. Build installer (outputs dist\ENVI-0.1.0-setup.exe)
just installer
```
