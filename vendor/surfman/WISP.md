# Surfman 0.14.0 for Wisp

Source is the Cargo registry release of surfman 0.14.0. The package retains the original build script, library sources, README and licenses. Examples, development resources and the matching example targets are omitted. Cargo uses this copy through the root manifest's crates.io patch. No registry files are edited.

## Windows WGL changes

The Windows test machine with NVIDIA driver 32.0.15.9649 hit an access violation in nvoglv64.dll from surfman's Device::new on the Servo WebGL worker while opening a D3D11 interop device. After initializing WGL first, the next failing operation was DXLockObjectsNV on first bind.

- In src/wgl/device.rs, initialize WGL only on Servo's WebGL worker when it has no current context, using the device's existing hidden window before DXOpenDeviceNV. Restore the previous binding and delete the bootstrap context immediately. The bootstrap context never draws UI or page content. Check the worker name in WebGLThread::run_on_own_thread on Servo upgrades.
- Bind the texture's registering context around DXLockObjectsNV and DXUnlockObjectsNV if needed. Restore the previous binding on scope exit. Widget surfaces skip this path.

Keep these changes separate from the browser's rendering loop. Toolbar and page composition still share the main window's surfman context. Check WebGL initialization, tab switching, dual-pane rendering and shutdown before removing this patch during a Servo update.
