empros-agent
============

Watches directories and writes the files created, changed and deleted under them to
CSV, TSV or JSON Lines files. It runs on Windows and Linux, uses the change
notifications of the operating system (no polling), and has no server to talk to.
The output can be read by any program; the
[Fess](https://fess.codelibs.org/) CSV list data store is one of them.

## Install

Packages for x86_64 and arm64 are on the
[releases page](https://github.com/codelibs/empros-agent/releases), with their checksums
in `SHA256SUMS`. Each holds the licenses of the libraries linked into the program
(`THIRD-PARTY-LICENSES.txt` and `COPYRIGHT-rust-std.html`; in `/usr/share/doc/empros-agent`
for the deb and rpm packages).

### Windows

Run `empros-agent-<version>-windows-<arch>-setup.exe`. It asks for the folder to watch,
installs the program into `C:\Program Files\empros-agent`, registers the `empros-agent`
service and starts it. The setup program is not code signed, so Windows warns about it
("Windows protected your PC"): compare the checksum, then choose "More info" and "Run
anyway".

Unattended, from an administrator prompt:

    start /wait empros-agent-<version>-windows-x86_64-setup.exe /S /WATCH="D:\share"

The exit code is 0 when installed, 2 when installed but the service did not start, and
otherwise the installation failed. `/WATCH` is not needed when there is a configuration.

The configuration (`agent.toml`), the list files (`output`) and the log (`logs`) are in
`C:\ProgramData\empros-agent`, which only administrators and the service can open.
After a change of the configuration, restart the service:

    net stop empros-agent
    net start empros-agent

Running a newer setup upgrades the program and keeps the configuration. Uninstalling
keeps that folder too. To run the service with another account, give it access to the
folder.

### Linux

    sudo apt install ./empros-agent_<version>-1_<arch>.deb     # Debian, Ubuntu
    sudo dnf install ./empros-agent-<version>-1.<arch>.rpm     # RHEL and compatible

Set the watched `path` in `/etc/empros-agent/agent.toml`, then:

    sudo systemctl enable --now empros-agent

The list files are written to `/var/lib/empros-agent/output` and the log goes to the
journal (`journalctl -u empros-agent`). The service runs as root; to use another account,
set `User=` with `systemctl edit empros-agent`, and give it access to the watched and
output directories. An upgrade keeps the configuration and restarts a running service.

One inotify watch is used per directory. If there are more directories than
`fs.inotify.max_user_watches`, raise it.

### Archives

The `zip` (Windows) and `tar.gz` (Linux) files hold the program and sample files for a
manual installation. On Windows, extract them where only administrators can write, for
example under `C:\Program Files`, copy `agent-sample.toml` to `agent.toml`, edit it and
use `service install`. To change to the setup program later, run `service uninstall`, run
the setup, and move your settings into its `agent.toml`. On Linux, put the program in
`/usr/bin`, `agent.toml` in `/etc/empros-agent/` and `empros-agent.service` in
`/etc/systemd/system/`.

## Usage

    empros-agent run -c agent.toml     # watch until Ctrl-C or SIGTERM
    empros-agent scan -c agent.toml    # write every file that exists now, then exit

Start from [dist/agent.toml](dist/agent.toml).

`scan` lists files only as `create`. It does not report what was deleted while the
agent was not running.

### Windows service

The setup program does this. Without it, from an administrator prompt:

    empros-agent service install -c "C:\Program Files\empros-agent\agent.toml"
    sc.exe start empros-agent
    sc.exe stop empros-agent
    empros-agent service uninstall

The service starts with Windows and runs as LocalSystem. To use another account,
change it with `sc.exe config empros-agent obj= ...`. LocalSystem reaches network
shares only as the computer account, so watch local directories on the file server.

If the service does not start, run `empros-agent run -c ...` in a console to see why.

## Configuration

| Key | Default | Meaning |
|---|---|---|
| `output_dir` | required | Where the list files are written. Not a watched directory or one that contains it |
| `format` | `csv` | `csv`, `tsv` or `jsonl` |
| `max_rows` | `10000` | Rows per file |
| `flush_interval_seconds` | `60` | A file is also written after this time |
| `columns` | `event_type`, `path`, `recursive`, `timestamp` | Columns and their order; `url` can be used too |
| `header` | `false` | Column names on the first line of CSV and TSV |
| `log_file` | standard error | Log file, 20 files of 10MB are kept |

Each `[[watch]]` table:

| Key | Default | Meaning |
|---|---|---|
| `path` | required | Directory to watch |
| `url` | none | Prefix that replaces `path` in the `url` column. `file:` URLs are percent-encoded |
| `events` | `create`, `modify`, `delete` | Events to report |
| `recursive` | `true` | Watch subdirectories |
| `include_directories` | `false` | Also report created directories |
| `include` | all | Regular expressions; only matching files are reported |
| `exclude` | none | Regular expressions; also applied to the directories below `path` |
| `exclude_no_extension` | `false` | Leave out files without an extension |

`include` and `exclude` are matched against the local path with `/` as separator.
The output directory and the log files are never reported. `output_dir` is recognised
inside a watched directory also through a link, a mapped drive or a share, but not
through a share of a directory below the watched one.

## Output

| Column | Meaning |
|---|---|
| `event_type` | `create`, `modify` or `delete` |
| `path` | Local path, with `/` as separator |
| `url` | `path` with the watched directory replaced by `url` |
| `recursive` | `true`: everything under this path. Only for removed directories |
| `timestamp` | When the last notification arrived; for `scan`, when it started |

A list file holds the changes to apply, not a history: several changes to one path
are merged, and deletes come first. It is not an audit log.

- A removed or renamed directory is one `delete` row with `recursive` set and a path
  ending in `/`. When the system does not say whether the old path was a file or a
  directory (Windows removals, and renames), there are two rows: the path, and the
  path with `/` and `recursive`.
- A directory that appears (created, moved in, renamed) is listed, one `create` row
  per file.
- A name that the format cannot hold (a tab or a line break in TSV, a name that is
  not UTF-8) is skipped and logged.

### Reading the files

- Apply the files in name order, each from top to bottom.
- A file that has its final name is complete (it is written as `*.tmp` first).
- The modification times increase in the same order, by a millisecond or more, if the
  file system lets the agent set them.
- The agent never removes the files. The reader does.

## Using with Fess

Start from [dist/agent-fess.toml](dist/agent-fess.toml). `format` must be `csv` or
`tsv` (`jsonl` is not read), `url` is required, and `columns` needs `recursive`, or
the content of a removed directory stays in the index. With the Linux packages, also set
`output_dir = "/var/lib/empros-agent/output"`, which the commands below open to Fess, and
remove `log_file` to keep the log in the journal.

Fess does not come with the CSV list data store. Install the `fess-ds-csv` plugin of your
Fess version first, under System > Plugin in the admin UI (the Docker image also takes
`FESS_PLUGINS=fess-ds-csv:<version>`). Without it the crawl job succeeds but reads
nothing.

Write `url` the way the URLs already in the index are written, because Fess deletes
by exact or prefix match. The Fess file crawler stores what it finds under a
directory as `file:/D:/share/...` (one slash), so for such an index use
`url = 'file:/D:/share/'`. What it finds under a UNC path is `file:////server/share/...`
(four slashes).

Create a data store with the handler `CsvListDataStore`. Parameter:

    directories=/path/to/output
    quote_disabled=false
    numOfThreads=1
    delete_old_docs=false
    time_to_live=52560000

For TSV use `separator_character=\t` and `quote_disabled=true`. With
`header = true` add `has_header_line=true`.

For `smb://` URLs, also give the account Fess reads the share with. Without it, created
and changed files are not indexed and the list file is deleted all the same:

    crawler.file.auth=fs
    crawler.file.auth.fs.scheme=SAMBA
    crawler.file.auth.fs.host=fileserver
    crawler.file.auth.fs.username=...
    crawler.file.auth.fs.password=...

Script:

    event_type=cell1
    url=cell2
    recursive=cell3

Fess deletes the files it has processed (`delete_processed_file`, on by default),
so it needs that permission on the directory. With the Windows setup, only administrators
can open it until you add the account of Fess:

    icacls C:\ProgramData\empros-agent\output /grant "DOMAIN\fess:(OI)(CI)M"

With the Linux packages, `/var/lib/empros-agent` is only open to root; give the account of
Fess access, for example:

    sudo setfacl -m u:fess:rx /var/lib/empros-agent
    sudo mkdir -p /var/lib/empros-agent/output
    sudo setfacl -m u:fess:rwx -m d:u:fess:r /var/lib/empros-agent/output

Fess reads the files in the order of their modification time: keep the time if you copy
them to the Fess server. With more than one thread, the order of deletes and creates is
not kept.

The Fess file crawler follows links to directories, the agent does not: changes behind a
link are not reported, and what Fess indexed under a link stays when the link is removed.

## Security

- The agent may run with many rights. Keep the program, the configuration, the
  output directory and the log directory writable only by administrators or by the
  account it runs as.
- Links and junctions below a watched directory are not followed. A user who can
  create them in a watched directory and swaps one in while it is being listed
  could still get names from outside it into the output.

## Limitations

- Changes made while the agent is stopped are not reported.
- If a watched directory is removed or renamed, or the system stops watching it, an
  error is logged and the agent keeps running without it. Restart the agent to watch
  it again.
- If the system loses notifications (buffer overflow), a warning is logged.
- Windows does not tell a permission change from a content change; both are `modify`.
- On Linux, changes that other hosts make on a network share are not notified.
- On Linux, a directory created while notifications were being lost may stay
  unwatched until the agent restarts.
- If a directory is replaced by a file of the same name within one output file, or by
  another directory when `events` has no `create`, rows for its old content are
  missing.

## Upgrading from 1.x (Java)

Version 2 is a rewrite with a new configuration format. Sending events to an empros
server or Elasticsearch was removed. Remove the old WinSW service first, as it has
the same name `empros-agent`; the setup program stops while it exists.

| 1.x | 2.x |
|---|---|
| `watchPathN` | `[[watch]]` `path` |
| `pathReplaceOldN` / `NewN` | `url` |
| `filewatcher.properties.kinds` | `events` |
| `includePathN` / `excludePathN` | `include` / `exclude` (now matched against the local path) |
| `excludeNoneFileExtension` (`true` in the shipped file) | `exclude_no_extension` (default `false`) |
| `eventSizeInRequest`, `operationInterval` | `max_rows`, `flush_interval_seconds` |
| `scanPathN` | `empros-agent scan` |

## Build

Rust 1.91 or later.

    cargo build --release

The program is `target/release/empros-agent` (`empros-agent.exe` on Windows). The
`package` workflow builds, installs and tests the packages on every push. The scripts in
`packaging` need [cargo-about](https://github.com/EmbarkStudios/cargo-about) for the
license notices; it fails on a dependency whose license `packaging/about.toml` does not
accept.

The `fess` workflow, started by hand under Actions, checks the agent against a real Fess on
Linux and Windows: it changes files while the agent watches them, loads the list files with
the CSV list data store and compares the index with a new crawl. On Windows it covers
`file:/D:/...`, UNC and `smb:` URLs. To run it on your machine, with Java 21 and Python 3:

    cargo build --release
    python3 tests/fess/verify.py

It downloads Fess and OpenSearch into `target/fess`. Ports 8080 and 9200 must be free: it
stops otherwise, as it empties the search index. On Windows run it from an
administrator prompt; it creates a share and a local account and removes them again.

## Release

Push a tag `empros-agent-<version>`, with the version of `Cargo.toml`. The `package`
workflow makes a draft release with the packages; publish it on GitHub. Its text is
`packaging/release-notes/<version>.md` if there is one, and is generated otherwise.

## License

[Apache License 2.0](LICENSE)
