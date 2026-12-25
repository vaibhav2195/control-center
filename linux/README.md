# Linux setup

Control Center uses [tuxedo-drivers](https://github.com/tuxedocomputers/tuxedo-drivers),
which speaks the same firmware protocol as the Windows driver.

The packages that [packaging/build.sh](../packaging/build.sh) builds do all of the steps
below, save the idle time across restarts and start the background program at login.
Reading the fans, keyboard and battery works on a P15 under Linux; the idle timer and the
background program were tested on a simulated one.

1. Get the driver source and apply the keyboard patch. Without it the driver does
   not recognise this laptop's keyboard type (`0x26`) and cannot turn the light off when
   idle; fans and battery do not need the patch.

   ```sh
   git clone https://github.com/tuxedocomputers/tuxedo-drivers
   cd tuxedo-drivers
   patch -p1 < /path/to/control-center/linux/tuxedo-drivers-p15-keyboard.patch
   ```

2. Build and install it as its README describes, then load the module:
   `sudo modprobe tuxedo_io`.

3. Allow your user to control the fans and the keyboard light:

   ```sh
   sudo cp 70-control-center-p15.rules /etc/udev/rules.d/
   sudo udevadm control --reload && sudo udevadm trigger
   ```

4. Build with `cargo build --release` and start `target/release/ccp15-tray`. Without the
   installer's rules, changing the charge limit needs root:
   `sudo target/release/ccctl battery limit 80`.

Fan RPM is not shown on Linux because the driver does not report it.
