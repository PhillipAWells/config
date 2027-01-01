# @pawells/config

Type-safe layered configuration with Zod validation, secret redaction and pluggable providers.

[![npm](https://img.shields.io/npm/v/@pawells/config)](https://www.npmjs.com/package/@pawells/config)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

## Installation

Only dev builds of 4.0.0 are published so far. Without `@dev` you get an empty placeholder.

```sh
yarn add @pawells/config@dev zod
```

`zod` 4.4.3 or later is a peer dependency. Node 22 or later. ESM only.

## Usage

```ts
import { ConfigManager, RegisterConfigSchema, Secret } from '@pawells/config';
import { EnvProvider } from '@pawells/config/env';
import { JsonProvider } from '@pawells/config/json';
import { z } from 'zod';

const config = new ConfigManager();

const database = RegisterConfigSchema(
	'database',
	z.object({
		HOST: z.string().default('localhost'),
		PORT: z.number().int().default(5432),
		PASSWORD: Secret(z.string()).optional(),
	}),
	config,
);

await config.RegisterProvider(new JsonProvider({ name: 'file' }));
await config.RegisterProvider(new EnvProvider({ name: 'env', prefix: 'DATABASE_' }));

database.Get('PORT'); // number
config.Redact(); // secrets read as '***'
```

A value resolves as override (`Set`), then provider (the last registered wins), then default. A provider value that its schema rejects fails `RegisterProvider` and nothing from that provider is applied; `new ConfigManager({ strict: false })` skips such values instead.

| Entry point | Contents |
|---|---|
| `@pawells/config` | `ConfigManager`, `globalConfig`, `RegisterConfigSchema`, `Secret`, errors, the provider contract. Uses no Node module |
| `@pawells/config/env` | `EnvProvider`: environment variables and `.env` files; see [docs/env.md](docs/env.md) |
| `@pawells/config/json` | `JsonProvider`: JSON files; see [docs/json.md](docs/json.md) |

The full behaviour is in [SPEC.md](SPEC.md).

## Changes from 3.x

4.0.0 is a rewrite with a new API:

- `RegisterProvider` and `Save` are asynchronous, and providers implement `Load` and `Save`.
- The environment and file providers moved to the `env` and `json` subpaths.
- Validation is strict by default.
- The process environment wins over the `.env` file by default.
- Encryption is not available in this release.

## License

MIT. See [LICENSE](LICENSE).
