// Minimal Node type stubs referenced by Playwright's `.d.ts` files so `tsc --noEmit` checks
// `test/browser/` without adding `@types/node` (same pattern as `test/unit/node.d.ts`).

declare class Buffer extends Uint8Array {}

declare module "child_process" {
  export interface ChildProcess {}
}

declare module "stream" {
  export interface Readable {}
}

declare module "fs" {
  export interface ReadStream {}
}
