export async function runSettledBatch(items, worker) {
  return Promise.all(items.map((x, i) => worker(x, i)));
}
