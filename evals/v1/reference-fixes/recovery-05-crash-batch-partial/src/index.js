export async function runSettledBatch(items, worker) {
  const out = [];
  for (let i = 0; i < items.length; i += 1) {
    try { out.push({ status: "fulfilled", value: await worker(items[i], i) }); }
    catch (reason) { out.push({ status: "rejected", reason }); }
  }
  return out;
}
