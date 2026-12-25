# Control Center P15

Keyboard light, fan and battery control for the COLORFUL P15 23 (a Clevo laptop),
written in Rust. It replaces the parts of the vendor's Control Center that you
need daily, and does not load any vendor library.

| | Windows | Linux |
|---|---|---|
| Talks to | `AcpiBridge.sys`, the driver already on the laptop | `tuxedo-drivers`, see [linux/README.md](linux/README.md) |
| Administrator rights | not needed | only to install the driver and udev rules |
| Runs without a window | no | yes, with an icon in the tray |
| Tested on the laptop | yes | installing, reading and a fixed fan speed; the rest on a simulated P15 |

## Install on Linux

For Linux Mint 22, Ubuntu 24.04 or newer, on a COLORFUL P15 23 only. Other models are
refused, because the driver talks to the fan controller.

Download the `.deb` from the
[releases](https://github.com/vaibhav2195/control-center/releases), then in the folder
it was saved to:

```sh
sudo apt install ./control-center-p15_*_amd64.deb
```

Log out and back in once; the icon is then in the tray. The driver is built for every
kernel by DKMS, which needs the kernel headers. With Secure Boot on, its key has to be
enrolled as well.

Uninstall with `sudo apt purge control-center-p15`.

To build the package yourself (needs Rust, git and dpkg-dev):

```sh
git clone https://github.com/vaibhav2195/control-center
cd control-center
packaging/build.sh
```

This also makes `dist/control-center-p15-installer.run`, which installs the same package
and removes older Clevo tools (`clevo-ctl`, `clevo-control` and the first version of this
app): run it with `sudo bash`.

## Use

On Windows, build with `cargo build --release`.

* `target/release/control-center` opens the window.
* `target/release/ccp15-tray` (Linux) runs in the background with an icon in the tray. It
  owns the fans, the light and the settings; the window and `ccctl` only talk to it. The
  window starts it when it is not running, and the installer makes it start at login.
* `target/release/ccctl` does the same from a terminal:

```sh
ccctl status
ccctl keyboard --color 00AAFF --brightness 60
ccctl keyboard --off
ccctl keyboard --idle-off 30   # off after 30 s without a key press; "never" keeps it on
ccctl keyboard --rainbow       # *
ccctl fan hold 70 --gpu 50     # *
ccctl fan curve                # * the curve set in the window
ccctl fan auto
ccctl battery limit 80
ccctl battery full
```

\* These need a running program: the one in the background, or else `ccctl` itself, which
then runs until Ctrl+C. On Windows it is the open window or `ccctl`.

The charge limit is stored by the laptop.

The keyboard has a single colour zone, so the rainbow is the whole keyboard going
through all colours, not a wave across the keys.

"Turn off when idle" sets the laptop's own idle timer, so it also works while the program
is closed. On Windows it also changes that setting of the vendor's software (bytes `0x224`
to `0x227` of `AppSettings` in the registry), which would otherwise bring the old time
back. On Linux it needs the driver patch in [linux](linux/README.md).

## Fan safety

* Closing the program, or a failing temperature sensor, returns the fans to the firmware.
* From 90 °C both fans run at 100 % until the laptop is below 80 °C again.
* Speeds below 25 % are not offered, because the fan may stall.
* On Linux a second small process watches the one in the background. If that crashes or is
  killed, it returns the fans to the firmware and starts it again.
* On Windows, if the program is *killed* (Task Manager), the last speed stays. Start it
  again or run `ccctl fan auto`.

## Background program

It does only what is needed at the moment. With the fans on automatic and one colour it
does not touch the hardware and wakes up every 10 seconds, to notice that the laptop was
asleep. With a fixed speed or a curve it reads the sensors every 2 seconds, and every
second while the window is open. The window is a separate program, so closing it frees all
of its memory. Both are connected by a socket in `$XDG_RUNTIME_DIR`, see
[src/remote.rs](src/remote.rs).

## Firmware protocol

Everything is one ACPI `_DSM` method on device `CLV0001`. Commands are in
[src/protocol.rs](src/protocol.rs), the Windows transport in
[src/backend/windows.rs](src/backend/windows.rs).

## License

GPL-2.0-or-later, see [LICENSE](LICENSE). The Linux package contains parts of
[tuxedo-drivers](https://github.com/tuxedocomputers/tuxedo-drivers) by TUXEDO Computers
GmbH, under the same license. There is no warranty; you use the fan control at your own
risk.
