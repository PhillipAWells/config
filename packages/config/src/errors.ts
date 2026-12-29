/**
 * Error classes. Messages carry key names, provider names and paths, never configuration values.
 */

/** Base class of every error this package throws. */
export class ConfigError extends Error {
	public readonly Code: string;

	public constructor(message: string, code = 'CONFIG_ERROR', options?: ErrorOptions) {
		super(message, options);
		this.name = new.target.name;
		this.Code = code;
	}
}

/** A key was registered again with a different schema. */
export class ConfigRegistrationError extends ConfigError {
	public constructor(key: string) {
		super(`Configuration key "${key}" is already registered with a different schema.`, 'CONFIG_REGISTRATION_ERROR');
	}
}

/** A registered key has no value in the requested tier. */
export class ConfigNotSetError extends ConfigError {
	public constructor(key: string) {
		super(`Configuration key "${key}" is not set.`, 'CONFIG_NOT_SET_ERROR');
	}
}

/** The key is not registered. */
export class ConfigNotRegisteredError extends ConfigError {
	public constructor(key: string) {
		super(`Configuration key "${key}" is not registered.`, 'CONFIG_NOT_REGISTERED');
	}
}

/** A value does not satisfy the schema of its key. */
export class ConfigValidationError extends ConfigError {
	public constructor(key: string, reason: string, options?: ErrorOptions) {
		super(`Validation Failed for Configuration "${key}": ${reason}`, 'CONFIG_VALIDATION_ERROR', options);
	}
}

/** Why a provider failed. */
export type ConfigProviderErrorCode =
	| 'PATH_TRAVERSAL'
	| 'SYMLINK_REJECTED'
	| 'NOT_A_FILE'
	| 'FILE_TOO_LARGE'
	| 'NOT_FOUND'
	| 'PARSE'
	| 'KEY_COLLISION'
	| 'UNSAFE_INTEGER'
	| 'INVALID_KEY'
	| 'INVALID_VALUE'
	| 'SAVE_UNSUPPORTED'
	| 'IO';

/** A provider could not load or save. It never carries file content. */
export class ConfigProviderError extends ConfigError {
	declare public readonly Code: ConfigProviderErrorCode;

	public constructor(code: ConfigProviderErrorCode, message: string) {
		super(message, code);
	}
}
