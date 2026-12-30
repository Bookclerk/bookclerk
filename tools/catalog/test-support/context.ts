// The context workerd hands a Worker's handlers, for tests that call them.

/** A context whose deferred work is left to run by itself. */
export const CONTEXT = {
  waitUntil: () => undefined,
  passThroughOnException: () => undefined,
} as unknown as ExecutionContext;
