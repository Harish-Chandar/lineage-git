# lineage

<p align="center">
  <img src="images/lineage1.png" alt="Commit graph and summary view" width="49%" />
  <img src="images/lineage2.png" alt="Commit details and diff view" width="49%" />
</p>

A terminal UI for browsing Git history. Renders a commit graph and shows
details, affected files, and searchable diffs for the selected commit.

## Install

```sh
./install.sh
```

Builds in release mode and installs `lineage` to `~/.local/bin` (or
`/usr/local/bin`, or `$PREFIX/bin` if set).

## Run

```sh
cd /path/to/any/repo
lineage
```

## Controls

The controls are naively modeled after Vim's navigation and searching.
| Key | Action |
| --- | --- |
| `j` / `k` | Move down / up |
| Digits then `j`/`k` | Move by N |
| `g g` / `G` | Jump to top / bottom |
| `h` / `l` | Move between Home, Files, Diff |
| `/` | Search |
| `n` / `N` | Next / previous match |
| `z` | Toggle Micro/Macro view |
| `r` | Reload history |
| Enter | Copy short commit hash |
| `q` | Quit |

