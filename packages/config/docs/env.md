# EnvProvider

`@pawells/config/env` loads environment variables and a `.env` file. The [file rules](../SPEC.md#file-rules) apply.

## Options

| Option        | Default         | Effect                                                                |
| ------------- | --------------- | --------------------------------------------------------------------- |
| `name`        | required        | Provider name                                                         |
| `path`        | `<cwd>/.env`    | The file; `false` reads the environment only. A missing file is empty |
| `precedence`  | `'environment'` | `'file'` lets the file override the environment                       |
| `prefix`      | none            | Keep variables that start with one of these                           |
| `allowedKeys` | none            | Keep these variables too                                              |
| `raw`         | `false`         | Load every value as text                                              |
| `env`         | `process.env`   | Replaces the environment                                              |

Without `prefix` and `allowedKeys` every variable is loaded. Loaded variables that no key is registered for stay in the manager until `DiscardUnregistered`; filter where the environment holds other secrets.

With `precedence: 'file'`, whoever can write the file (by default in the working directory) controls the values.

## File grammar

One `KEY=value` per line, with an optional `export` prefix. Blank lines, lines starting with `#` and lines without `=` are skipped. Later duplicates win. Inside double quotes `\\` and `\"` are escapes; single-quoted text is literal. In an unquoted value, whitespace followed by `#` starts a comment. Values cannot span lines. Invalid UTF-8 fails with the line number.

## Typing

Unless `raw` is set, `true`, `false`, `null`, quoted JSON strings, exact numbers and JSON arrays of one scalar type are typed; everything else, including JSON objects and integers that JavaScript cannot hold, stays text. The original text is kept, so a string key receives it unchanged.

## Save

Each entry is written as `KEY="value"`, preceded by its description as a comment. A secret in a template and an unset key are written as `KEY=`. Arrays and objects are written as compact JSON, dates as ISO text. A key that would not read back (empty, a leading `#`, `=`, whitespace, control characters) fails with `INVALID_KEY`, and a value with a line break with `INVALID_VALUE`; nothing is written then.
