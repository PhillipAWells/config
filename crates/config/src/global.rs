//! The process-wide configuration manager.
//!
//! This module holds one [`ConfigManager`] in a `static` (its constructor is a
//! `const fn`, so no lazy initialisation is needed) and exposes it through
//! [`manager`]. Every manager method is reached through it; the module adds no
//! second path to any of them. Prefer an owned [`ConfigManager`] where you can
//! pass one around; use this module for code that has no good place to carry
//! it.
//!
//! # Trust model
//!
//! The global manager is shared by every crate linked into the process, with
//! no access control: any code can register keys and providers, `set` an
//! override that beats every provider, install the warning handler, turn
//! strict mode on or off, or `reset` everything. Treat it as trusted,
//! process-wide state, and keep keys whose integrity matters (credentials,
//! security switches) in an owned [`ConfigManager`] that only the owning code
//! can reach. State is process-wide, so tests that touch it must use unique
//! key names and serialise around [`ConfigManager::reset`].
//!
//! # Examples
//!
//! ```
//! use pawells_config::global;
//! use pawells_config::key::ConfigKey;
//!
//! let port = ConfigKey::<u16>::builder("GLOBAL_DOC_PORT")
//!     .default_value(8080)
//!     .build()?;
//! global::manager().register(&port)?;
//! assert_eq!(global::manager().get(&port)?, 8080);
//! global::manager().set(&port, 9090)?;
//! assert_eq!(global::manager().get(&port)?, 9090);
//! # Ok::<(), pawells_config::error::ConfigError>(())
//! ```

use crate::manager::ConfigManager;

static DEFAULT: ConfigManager = ConfigManager::new();

/// Returns the process-wide default manager.
///
/// See the [module documentation](self) for the trust model: every crate in
/// the process shares this manager.
///
/// # Examples
///
/// ```
/// use pawells_config::global;
/// use pawells_config::key::ConfigKey;
///
/// let key = ConfigKey::<String>::builder("GLOBAL_DOC_MANAGER").build()?;
/// global::manager().register(&key)?;
/// assert!(global::manager().list_registered_keys().contains(&"GLOBAL_DOC_MANAGER".to_owned()));
/// # Ok::<(), pawells_config::error::ConfigError>(())
/// ```
#[must_use]
pub fn manager() -> &'static ConfigManager {
    &DEFAULT
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};

    use crate::test_support::lock;

    use super::*;
    use crate::error::ConfigError;
    use crate::key::ConfigKey;
    use crate::memory::MemoryProvider;
    use crate::provider::SaveMode;
    use crate::value::ConfigValue;

    /// The default manager is shared by every test in this process. Each test
    /// holds this lock for its whole body so the one test that calls `reset`
    /// cannot wipe state under another; each test also uses unique key names.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        lock(&SERIAL)
    }

    #[test]
    fn register_set_get() {
        let _guard = serial();
        let key = ConfigKey::<u16>::builder("T_RSG_PORT")
            .default_value(80)
            .build()
            .unwrap();
        manager().register(&key).unwrap();
        assert_eq!(manager().get(&key).unwrap(), 80);
        manager().set(&key, 81).unwrap();
        assert_eq!(manager().get(&key).unwrap(), 81);
        assert_eq!(
            manager().get_value("T_RSG_PORT").unwrap(),
            ConfigValue::Int(81)
        );
    }

    #[test]
    fn provider_layering() {
        let _guard = serial();
        let key = ConfigKey::<String>::builder("T_PL_NAME")
            .default_value("d".to_owned())
            .build()
            .unwrap();
        manager().register(&key).unwrap();
        let first =
            MemoryProvider::new("first").with("T_PL_NAME", ConfigValue::String("one".to_owned()));
        let second =
            MemoryProvider::new("second").with("T_PL_NAME", ConfigValue::String("two".to_owned()));
        manager().register_provider(&first).unwrap();
        assert_eq!(manager().get(&key).unwrap(), "one");
        manager().register_provider(&second).unwrap();
        assert_eq!(manager().get(&key).unwrap(), "two");
        manager().set(&key, "o".to_owned()).unwrap();
        assert_eq!(manager().get(&key).unwrap(), "o");
    }

    #[test]
    fn redact_hides_secrets() {
        let _guard = serial();
        let secret = ConfigKey::<String>::builder("T_RED_SECRET")
            .default_value("hunter2".to_owned())
            .secret()
            .build()
            .unwrap();
        let plain = ConfigKey::<String>::builder("T_RED_PLAIN")
            .default_value("shown".to_owned())
            .build()
            .unwrap();
        manager().register(&secret).unwrap();
        manager().register(&plain).unwrap();
        let view = manager().redact();
        assert_eq!(view["T_RED_SECRET"], ConfigValue::String("***".to_owned()));
        assert_eq!(view["T_RED_PLAIN"], ConfigValue::String("shown".to_owned()));
    }

    #[test]
    fn get_required_through_manager() {
        let _guard = serial();
        let key = ConfigKey::<String>::builder("T_REQ_URL").build().unwrap();
        manager().register(&key).unwrap();
        assert_eq!(
            manager().get_required("T_REQ_URL").unwrap_err(),
            ConfigError::Required {
                key: "T_REQ_URL".to_owned()
            }
        );
        manager().set(&key, "db://host".to_owned()).unwrap();
        assert_eq!(manager().get_required("T_REQ_URL").unwrap(), "db://host");
    }

    #[test]
    fn save_writes_registered_keys() {
        let _guard = serial();
        let key = ConfigKey::<u16>::builder("T_SAVE_PORT")
            .default_value(5)
            .build()
            .unwrap();
        manager().register(&key).unwrap();
        let sink = MemoryProvider::new("sink");
        manager().save(&sink, SaveMode::Template).unwrap();
        assert!(sink.saved().iter().any(|e| e.key == "T_SAVE_PORT"));
    }

    #[test]
    fn reset_clears_everything() {
        let _guard = serial();
        let key = ConfigKey::<u16>::builder("T_RESET_PORT")
            .default_value(1)
            .build()
            .unwrap();
        manager().register(&key).unwrap();
        assert!(
            manager()
                .list_registered_keys()
                .contains(&"T_RESET_PORT".to_owned())
        );
        manager().reset();
        assert!(manager().list_registered_keys().is_empty());
        assert!(matches!(
            manager().get(&key).unwrap_err(),
            ConfigError::NotRegistered { .. }
        ));
    }
}
