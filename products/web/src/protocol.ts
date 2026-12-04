export type * from "../../../core/protocol/schema/typescript/v2/index.ts";

/** Compare decimal database identifiers without rounding them to JavaScript numbers. */
export function compareRowIds(left: string, right: string): number {
  const a = BigInt(left);
  const b = BigInt(right);
  return a < b ? -1 : a > b ? 1 : 0;
}
