# core-fs

Your own files, read as your own account. Anything your account can read,
core-fs can read; anything it cannot, core-fs cannot either.

## Tools

- `read_file` `{ "path": "<path>" }`: the file's text. Paths may be absolute,
  or relative to your home directory. Files over 1 MiB, and files that are not
  UTF-8 text, are refused with a message saying so.
- `list_directory` `{ "path": "<path>" }`: the directory's entries, sorted by
  name, each with its type (`file`, `dir`, `symlink` or `other`) and, for
  files, its size in bytes. The path defaults to your home directory.

Errors such as a missing file or a permission denied are returned as tool
errors with the system's message, so you can correct the path and retry.
