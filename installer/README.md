# ENVI NSIS Installer

Minimal per-user Windows installer (1 click install, auto-closes when finished and launches `envi.exe`).

## Build
```powershell
# 1. Install NSIS
scoop install nsis

# 2. Build release binary
cargo build --release --bin envi

# 3. Build installer (outputs dist\ENVI-x.y.z-setup.exe)
just installer
```
