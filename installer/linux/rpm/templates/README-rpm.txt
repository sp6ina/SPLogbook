SPLogbook — Linux RPM package

Package:        splogbook
Version:        1.3.0
Release:        1
Architecture:   x86_64
Installed root: /opt/SPLogbook
Launcher:       /usr/bin/splogbook

This is a binary RPM built from the verified SPLogbook portable payload.  It
does not contain a source RPM, build recipes or a package repository.

The application keeps all user data outside the package:

  configuration  $XDG_CONFIG_HOME/splogbook
  data / QSO DB  $XDG_DATA_HOME/splogbook
  state / logs   $XDG_STATE_HOME/splogbook
  cache          $XDG_CACHE_HOME/splogbook

Install, upgrade, downgrade, reinstall and erase never modify or delete QSO
databases, WAL/SHM files, station configuration, ADIF/Cabrillo exports or
backups.

Run:

  splogbook

Hamlib is not bundled.  Native CAT, TCI and FLRig work without it.  To use
a radio or rotator through Hamlib, install the distribution package (the RPM
only suggests it) and start rigctld/rotctld, or connect to a daemon that
already runs on this or another computer:

  Fedora:              sudo dnf install hamlib
  openSUSE Tumbleweed: sudo zypper install hamlib

Licenses:

  GPL-3.0-or-later              /opt/SPLogbook/LICENSE

This package is a CI artifact in M3-I and is not published as a public RPM
repository or GitHub Release asset.
