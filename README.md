# Drive Catalog

Keeps a searchable list of what is on your drives, so you can find a file without plugging
the drive in. It records names, folders, sizes and dates. File contents are not read, and
nothing is written to a scanned drive.

- `DriveCatalog.exe`: the window
- `drivecat.exe`: the command line

Both are standalone and use the same catalog, `DriveCatalog\catalog.db` in your user folder.
`--db <file>` selects another one.

## Window

- **Scan a drive**: pick a plugged-in drive, give it a name and a note (where it is kept).
  You can search while it scans. A scan that is stopped or fails leaves the catalog as it was.
- **Search**: part of a name, or wildcards such as `*.blend`. Choose file names, folder names
  or both. Include a `\` to search whole paths: `holiday\` finds everything inside folders
  whose name ends in "holiday". Click a column title to sort; double-click a file to see its
  folder, or a folder to open it. Up to 5,000 results are shown.
- **Browse folders**: pick a drive on the left; double-click opens a folder, Backspace goes up.
- **Right-click a drive** to rename, rescan, export to CSV or remove it from the catalog.
- **Right-click a file** to copy its path, or open it in Explorer if the drive is plugged in.

## Command line

    drivecat scan H: --name "Blue disk" --note "top shelf"
    drivecat list
    drivecat find "*.blend"
    drivecat find holiday --drive 2
    drivecat find holiday --folders
    drivecat find holiday --files
    drivecat ls 2 Photos/2019
    drivecat errors 2
    drivecat export 2 files.csv
    drivecat remove 2 --yes

## Cloned drives

A clone has the same volume ID as its original, and many USB docks hide the disk's own serial
number, so the two can look alike. When you scan the second one, choose "Add as a separate
drive" (command line: `--new`); otherwise it replaces the first one's list.

## Backup

Close the program, then copy `catalog.db`.

## License

MIT, see [LICENSE](LICENSE).
