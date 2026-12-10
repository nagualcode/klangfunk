# Flatpak (x86_64)

Built on a Mac with a Lima VM (Apple `vz` + Rosetta), so the x86_64 toolchain runs at near-native speed:

```sh
limactl create --name=flat --vm-type=vz --rosetta --cpus=8 --memory=12 --disk=60 template:ubuntu-24.04
limactl start flat
limactl shell flat -- sudo apt-get install -y flatpak flatpak-builder
limactl shell flat -- flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
limactl shell flat -- flatpak-builder --arch=x86_64 --user --install-deps-from=flathub --force-clean \
  --disable-rofiles-fuse --repo=$HOME/fb/repo $HOME/fb/build packaging/flatpak/com.jardimsonoro.KlangFunk.yml
limactl shell flat -- flatpak build-bundle --arch=x86_64 $HOME/fb/repo KlangFunk-x86_64.flatpak com.jardimsonoro.KlangFunk
```

Notes
- The runtime is 25.08: the Rust extension of 24.08 has rustc 1.89, and egui 0.37 needs 1.95.
- The build step reaches the network (cargo). For Flathub, replace it with `cargo vendor` sources.
- `--device=all` exposes ALSA hardware directly, so a multichannel USB card (headphones on outputs 3+4) is listed.
- `openh264` fails to install under Rosetta inside the VM; it is an optional codec the app does not use.
