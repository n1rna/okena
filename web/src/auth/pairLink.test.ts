import { describe, expect, test } from "bun:test";
import { hashWithoutPair, pairCodeFromHash } from "./pairLink";

describe("a pairing link", () => {
  test("carries its code in the fragment", () => {
    expect(pairCodeFromHash("#pair=ABCD-EFGH")).toBe("ABCD-EFGH");
    expect(pairCodeFromHash("#pair=abcd-efgh")).toBe("ABCD-EFGH");
    expect(pairCodeFromHash("#view=setup&pair=ABCD-EFGH")).toBe("ABCD-EFGH");
  });

  test("without a code is no link", () => {
    expect(pairCodeFromHash("")).toBeNull();
    expect(pairCodeFromHash("#")).toBeNull();
    expect(pairCodeFromHash("#pair=")).toBeNull();
    expect(pairCodeFromHash("#pair=%20")).toBeNull();
    expect(pairCodeFromHash("#view=setup")).toBeNull();
  });

  test("leaves the rest of the fragment once its code is taken", () => {
    expect(hashWithoutPair("#pair=ABCD-EFGH")).toBe("");
    expect(hashWithoutPair("#view=setup&pair=ABCD-EFGH")).toBe("#view=setup");
    expect(hashWithoutPair("#view=setup")).toBe("#view=setup");
  });
});
