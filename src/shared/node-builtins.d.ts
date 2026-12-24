declare module 'node:fs' {
  export interface DirentEntry {
    name: string;
    isFile(): boolean;
    isDirectory(): boolean;
  }
  export function existsSync(path: string | URL): boolean;
  export function readFileSync(path: string | URL, encoding: 'utf8'): string;
  export function readdirSync(path: string | URL): string[];
  export function readdirSync(path: string | URL, options: { withFileTypes: true }): DirentEntry[];
}

declare module 'node:crypto' {
  export function generateKeyPairSync(
    type: 'ed25519',
    options: {
      publicKeyEncoding: { type: 'spki'; format: 'pem' };
      privateKeyEncoding: { type: 'pkcs8'; format: 'pem' };
    },
  ): { publicKey: string; privateKey: string };
}

declare module 'node:test' {
  export interface TestContext {
    readonly name: string;
    plan(count: number): void;
    skip(message?: string): void;
    todo(message?: string): void;
    test(name: string, fn: (t: TestContext) => void | Promise<void>): Promise<void>;
  }

  export type TestFn = (t: TestContext) => void | Promise<void>;

  export interface TestOptions {
    skip?: boolean | string;
    todo?: boolean | string;
    only?: boolean;
    timeout?: number;
    concurrency?: number | boolean;
  }

  export function test(name: string, fn: TestFn): Promise<void>;
  export function test(name: string, options: TestOptions, fn: TestFn): Promise<void>;
  export function describe(name: string, fn: () => void | Promise<void>): Promise<void>;
  export function it(name: string, fn: TestFn): Promise<void>;
  export function before(fn: () => void | Promise<void>): void;
  export function after(fn: () => void | Promise<void>): void;
  export function beforeEach(fn: () => void | Promise<void>): void;
  export function afterEach(fn: () => void | Promise<void>): void;

  export default test;
}

declare module 'node:assert/strict' {
  export interface AssertStrict {
    (value: unknown, message?: string | Error): asserts value;
    ok(value: unknown, message?: string | Error): asserts value;
    equal(actual: unknown, expected: unknown, message?: string | Error): void;
    strictEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    notEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    notStrictEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    deepEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    deepStrictEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    notDeepEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    notDeepStrictEqual(actual: unknown, expected: unknown, message?: string | Error): void;
    match(value: string, regExp: RegExp, message?: string | Error): void;
    doesNotMatch(value: string, regExp: RegExp, message?: string | Error): void;
    throws(
      block: () => unknown,
      error?: RegExp | ErrorConstructor | ((err: unknown) => boolean),
      message?: string | Error,
    ): void;
    rejects(
      block: Promise<unknown> | (() => Promise<unknown>),
      error?: RegExp | ErrorConstructor | ((err: unknown) => boolean),
      message?: string | Error,
    ): Promise<void>;
    fail(message?: string | Error): never;
  }

  const assert: AssertStrict;
  export default assert;
  export const {
    ok,
    equal,
    strictEqual,
    notEqual,
    notStrictEqual,
    deepEqual,
    deepStrictEqual,
    notDeepEqual,
    notDeepStrictEqual,
    match,
    doesNotMatch,
    throws,
    rejects,
    fail,
  } = assert;
}
