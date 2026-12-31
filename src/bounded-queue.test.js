import assert from "node:assert/strict";
import test from "node:test";
import { mapBounded } from "./bounded-queue.js";

test("mapBounded limits concurrency and retains successes when one task fails", async () => {
  let active = 0;
  let maximumActive = 0;
  const settled = [];
  const results = await mapBounded(["a", "b", "c", "d", "e"], 3, async (value) => {
    active += 1;
    maximumActive = Math.max(maximumActive, active);
    await new Promise((resolve) => setTimeout(resolve, value === "a" ? 8 : 2));
    active -= 1;
    if (value === "c") throw new Error("safe test failure");
    return value.toUpperCase();
  }, (value, _index, result) => settled.push([value, result.ok]));

  assert.equal(maximumActive, 3);
  assert.deepEqual(results.map((result) => result.ok), [true, true, false, true, true]);
  assert.deepEqual(results.filter((result) => result.ok).map((result) => result.value), ["A", "B", "D", "E"]);
  assert.equal(settled.length, 5);
});
