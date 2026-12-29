# JsonProvider

`@pawells/config/json` loads and saves one JSON file. The [file rules](../SPEC.md#file-rules) apply.

## Options

| Option     | Default             | Effect                                                           |
| ---------- | ------------------- | ---------------------------------------------------------------- |
| `name`     | required            | Provider name                                                    |
| `path`     | `<cwd>/config.json` | The file                                                         |
| `required` | `false`             | A missing file fails with `NOT_FOUND` instead of loading nothing |

## Load

- The root must be an object. A nested object becomes `SECTION_FIELD` keys; case is not changed. Two keys that flatten to the same name fail with `KEY_COLLISION`.
- Scalars, `null` and arrays of one scalar type are loaded. Deeper objects and mixed arrays are dropped without a warning.
- `__proto__`, `constructor` and `prototype` keys are skipped.
- A syntax error reports the line and column only, without the parser message.
- An integer that JavaScript cannot hold fails with `UNSAFE_INTEGER`; a number out of range fails with `PARSE`.

## Save

Keys are grouped by section, indented with tabs, without a trailing newline. A secret in a template is `null`; an unset key is left out. A name that is both a value and a section fails with `KEY_COLLISION`.
