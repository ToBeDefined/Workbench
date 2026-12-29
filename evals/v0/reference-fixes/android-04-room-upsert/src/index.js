export function upsertEntity(list, entity) {
  const base = [];
  const idxById = new Map();
  for (const item of list || []) {
    if (!idxById.has(item.id)) {
      idxById.set(item.id, base.length);
      base.push({ id: item.id, value: item.value, createdAt: item.createdAt, updatedAt: item.updatedAt });
    }
  }
  const created = entity.createdAt !== undefined ? entity.createdAt : entity.updatedAt;
  if (idxById.has(entity.id)) {
    const i = idxById.get(entity.id);
    base[i] = { id: entity.id, value: entity.value, createdAt: base[i].createdAt, updatedAt: entity.updatedAt };
  } else {
    base.push({ id: entity.id, value: entity.value, createdAt: created, updatedAt: entity.updatedAt });
  }
  return base;
}
