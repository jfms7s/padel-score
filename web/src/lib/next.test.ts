import { describe, expect, it } from 'vitest';
import { loginPath, safeNext } from './next';

describe('the next path guard', () => {
	it('next_param_rejects_external_and_protocol_relative', () => {
		for (const bad of [
			'https://evil.example/',
			'http:/evil.example',
			'javascript:alert(1)',
			'//evil.example/path',
			'/\\evil.example',
			'\\\\evil.example',
			'/\t/evil.example',
			'/\n/evil.example',
			// Dot segments that resolve to a protocol-relative path.
			'/.//evil.example',
			'/%2e%2e//evil.example/x',
			'/a/..//evil',
			'/%2E/evil',
			'/a/./b',
			'/..',
			' /account',
			'account',
			'',
			null,
			undefined,
			'/'.padEnd(3000, 'a')
		]) {
			expect(safeNext(bad), String(bad)).toBe('/');
		}
	});

	it('rejects whitespace, control characters and backslashes anywhere in the path', () => {
		for (const bad of ['/a b', '/a\tb', '/a\nb', '/a\x00b', '/a\x1fb', '/a\x7fb', '/a\\b', '/a?x=\\y', '/a?x= y']) {
			expect(safeNext(bad), JSON.stringify(bad)).toBe('/');
		}
	});

	it('rejects a path of exactly the limit plus one, and keeps one at the limit', () => {
		expect(safeNext('/'.padEnd(2049, 'a'))).toBe('/');
		expect(safeNext('/'.padEnd(2048, 'a'))).toBe('/'.padEnd(2048, 'a'));
	});

	it('rejects sign-in only as the exact path', () => {
		expect(safeNext('/login')).toBe('/');
		expect(safeNext('/login#x')).toBe('/');
		expect(safeNext('/login-help')).toBe('/login-help');
		expect(safeNext('/login/x')).toBe('/login/x');
	});

	it('keeps dots and percent signs that are not dot segments', () => {
		expect(safeNext('/a.b')).toBe('/a.b');
		expect(safeNext('/a/b.c?x=..')).toBe('/a/b.c?x=..');
	});

	it('keeps same-site paths with their query', () => {
		expect(safeNext('/account')).toBe('/account');
		expect(safeNext('/link?x=1')).toBe('/link?x=1');
		expect(safeNext('/s/abc')).toBe('/s/abc');
	});

	it('drops a fragment, which can hold a secret code', () => {
		expect(safeNext('/invite#code')).toBe('/invite');
	});

	it('never sends a sign-in back to the sign-in page', () => {
		expect(safeNext('/login?next=/account')).toBe('/');
	});

	it('builds the login path, encoding next', () => {
		expect(loginPath('/account')).toBe('/login?next=%2Faccount');
		expect(loginPath('/')).toBe('/login');
		expect(loginPath('//evil.example')).toBe('/login');
	});
});
