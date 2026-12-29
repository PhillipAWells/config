/**
 * Layered configuration with Zod validation and secret redaction. This entry point uses no Node
 * module; the file and environment providers are in the `env` and `json` subpaths.
 */
export {
	ConfigError,
	ConfigNotRegisteredError,
	ConfigNotSetError,
	ConfigProviderError,
	type ConfigProviderErrorCode,
	ConfigRegistrationError,
	ConfigValidationError,
} from './errors.js';
export {
	ConfigManager,
	type ConfigManagerOptions,
	type ConfigSource,
	globalConfig,
	type RegisterOptions,
	type SaveOptions,
	type ValidationWarningHandler,
} from './manager.js';
export type { ConfigProvider, LoadedValue, ProviderSaveOptions, SaveEntry, SaveMode } from './provider.js';
export { type ConfigSchemaObject, RegisterConfigSchema } from './schema.js';
export { Secret } from './secret.js';
