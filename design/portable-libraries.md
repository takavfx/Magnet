# Portable libraries

Choose a parent directory on a local disk or a directly attached external disk,
then enter a library name. Magnet creates a new directory with that name and
places `library.sqlite3`, `library.lock`, and `files/` inside it. Existing files
and directories are never overwritten. The library
UUID lives in the database; file keys are relative to `files/` so a different
mount point or Mac does not change tag associations. Derived thumbnails are
stored alongside the database. The machine's registry stores the current
location and active library, not the file catalog.

Open a moved library with **Open existing library…** in the setup wizard.
If the previous location is unavailable, Magnet updates the registry entry
for the same UUID. A second accessible copy with the same UUID is rejected.
If the active external disk is absent at startup, Magnet opens the local
default library without recreating the missing package.

Use Finder to organize originals under `files/`. After moving or renaming a
file, scan the library and use **Missing files** to select its new location.
Relinking transfers its tags to the selected file. Magnet does not infer
renames automatically.

Portable databases use SQLite's `DELETE` rollback journal and an exclusive
process lock. Close Magnet before copying the entire library folder or ejecting
the disk. The lock prevents two Magnet processes from opening the same package
on a filesystem that supports the required locking. Network shares are not a
supported multi-user database deployment: filesystem locking and durability
vary. For a server, keep SQLite on the server's local disk and expose access
through a service. Local legacy libraries retain WAL and their existing paths;
they are not automatically converted into portable packages.
