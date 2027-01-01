# config

Configuration loading with pluggable providers.

[![CI](https://github.com/PhillipAWells/config/actions/workflows/ci.yml/badge.svg?branch=dev)](https://github.com/PhillipAWells/config/actions/workflows/ci.yml)
[![Release](https://github.com/PhillipAWells/config/actions/workflows/release.yml/badge.svg?event=push)](https://github.com/PhillipAWells/config/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![Sponsor](https://img.shields.io/github/sponsors/PhillipAWells)](https://github.com/sponsors/PhillipAWells)

There is no stable release of 4.0.0 yet, only dev builds.

| Package | Description |
| --- | --- |
| [`@pawells/config`](./packages/config/README.md) | npm package. Layered configuration with Zod validation, for Node.js 22 and later |
| [`pawells-config`](./crates/config/README.md) | Rust crate. Typed, layered configuration and a credential store |

Both share the behaviour recorded in [`testdata/vectors`](./testdata/README.md).

## Installation

Install the dev build. Without `@dev` you get an empty placeholder until the first release.

```sh
yarn add @pawells/config@dev zod
```

The crate is in the `pawells` Cargo registry; its [README](./crates/config/README.md#installation) shows how to depend on it.

## Usage

Each package README shows its use. To work on the repository, with Node, Yarn and stable Rust:

```sh
yarn install
sh scripts/check.sh
```

## License

[MIT](./LICENSE)
