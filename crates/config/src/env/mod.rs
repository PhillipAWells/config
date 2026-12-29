//! The environment-file configuration provider.
//!
//! [`EnvProvider`] loads the process environment overlaid with a `.env` file
//! and writes `.env` files. The text codec is public as [`parse_dotenv`],
//! [`quote_dotenv_value`] and [`serialize_value`].

mod parse;
mod provider;

pub use parse::{parse_dotenv, quote_dotenv_value, serialize_value};
pub use provider::{EnvPrecedence, EnvProvider, EnvSource};
