import { describe, expect, it } from 'vitest';
import {
	ConfigError,
	ConfigNotRegisteredError,
	ConfigNotSetError,
	ConfigProviderError,
	ConfigRegistrationError,
	ConfigValidationError,
} from '../src/errors.js';

describe('errors', () => {
	it.each([
		[new ConfigError('boom'), 'CONFIG_ERROR', 'ConfigError'],
		[new ConfigRegistrationError('K'), 'CONFIG_REGISTRATION_ERROR', 'ConfigRegistrationError'],
		[new ConfigNotSetError('K'), 'CONFIG_NOT_SET_ERROR', 'ConfigNotSetError'],
		[new ConfigNotRegisteredError('K'), 'CONFIG_NOT_REGISTERED', 'ConfigNotRegisteredError'],
		[new ConfigValidationError('K', 'why'), 'CONFIG_VALIDATION_ERROR', 'ConfigValidationError'],
		[new ConfigProviderError('PARSE', 'bad'), 'PARSE', 'ConfigProviderError'],
	])('%s carries its code and name', (error, code, name) => {
		expect(error).toBeInstanceOf(ConfigError);
		expect(error).toBeInstanceOf(Error);
		expect(error.Code).toBe(code);
		expect(error.name).toBe(name);
	});
});
