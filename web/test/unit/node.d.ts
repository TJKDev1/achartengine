// The parts of Node's test runner and assertions the unit tests use, declared here so that
// type-checking them needs no `@types/node`.

declare module "node:test" {
  export function test(name: string, run: () => void | Promise<void>): Promise<void>;
}

declare module "node:assert/strict" {
  function ok(value: unknown, message?: string): asserts value;
  namespace ok {
    function ok(value: unknown, message?: string): asserts value;
    function equal(actual: unknown, expected: unknown, message?: string): void;
    function deepEqual(actual: unknown, expected: unknown, message?: string): void;
    function throws(run: () => unknown, expected?: RegExp | object | ((thrown: unknown) => boolean), message?: string): void;
    function doesNotThrow(run: () => unknown, message?: string): void;
  }
  export default ok;
}
