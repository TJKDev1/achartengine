/** A call the chart refused, or a fault that stopped it, with a message for the page. */
export class ChartError extends Error {
  override name = "ChartError";
}

/**
 * `thrown` as a `ChartError` if the engine threw it as one, which the glue does as an `Error`
 * named `ChartError`, and `null` for anything else, such as a trap in the module.
 */
export function asChartError(thrown: unknown): ChartError | null {
  if (thrown instanceof ChartError) {
    return thrown;
  }
  if (thrown instanceof Error && thrown.name === "ChartError") {
    return new ChartError(thrown.message);
  }
  return null;
}

/** The message of `thrown`, whatever it is. */
export function messageOf(thrown: unknown): string {
  return thrown instanceof Error ? thrown.message : String(thrown);
}
