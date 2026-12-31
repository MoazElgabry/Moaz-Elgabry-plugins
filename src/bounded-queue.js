export async function mapBounded(items, limit, task, onSettled = () => {}) {
  if (!Number.isSafeInteger(limit) || limit < 1) throw new RangeError("Concurrency limit must be a positive integer.");
  const results = new Array(items.length);
  let nextIndex = 0;
  const worker = async () => {
    while (true) {
      const index = nextIndex++;
      if (index >= items.length) return;
      let result;
      try {
        result = { ok: true, value: await task(items[index], index) };
      } catch (error) {
        result = { ok: false, error };
      }
      results[index] = result;
      onSettled(items[index], index, result);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}
