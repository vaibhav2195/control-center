# Control Center P15

Keyboard light, fan and battery control for the COLORFUL P15 23.

* `ccp15-tray` runs in the background with an icon in the tray. It holds the fan
  speed or curve and keeps the rainbow going, and starts at login. To stop that,
  turn it off in "Startup Applications".
* `control-center` opens the window ("Control Center P15" in the menu, or a click
  on the icon). Closing the window does not end the background program; "Quit" in
  the icon's menu does, and returns the fans to the firmware.
* `ccctl --help` lists the same functions for the terminal.

None of them needs root. Fans work for whoever is logged in at the laptop; the
keyboard light and charge limit need membership in the "video" group. Everybody who
may use sudo gets it with the installation, others with
`sudo usermod -aG video NAME`. It counts from the next login.

`ccctl keyboard --idle-off 30` turns the keyboard light off after 30 seconds
without a key press. The laptop does this itself, also while no program is open,
and the time is kept across restarts.

The kernel driver is tuxedo-drivers 4.26.1 with a patch for this laptop's
keyboard. DKMS builds it for every new kernel; `dkms status` shows the result.

Uninstall: `sudo apt purge control-center-p15`. What the installer removed of
older tools is kept in `/var/backups/control-center-p15`.
