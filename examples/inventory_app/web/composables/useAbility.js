import { computed } from 'vue';
import { usePage } from '@inertiajs/vue3';

export function readPermissions(page) {
  const props = page?.props ?? {};
  const out = [];
  const list = props.auth?.permissions ?? props.permissions ?? [];
  if (Array.isArray(list)) {
    for (const p of list) out.push(String(p));
  }
  const abilities = props.auth?.abilities ?? props.abilities ?? [];
  if (Array.isArray(abilities)) {
    for (const rule of abilities) {
      if (!rule || typeof rule !== 'object') continue;
      const action = rule.action === 'manage' ? '*' : String(rule.action ?? '');
      const subject = rule.subject === 'all' ? '*' : String(rule.subject ?? '');
      if (!action || !subject) continue;
      const perm = action === '*' && subject === '*' ? '*' : `${subject}:${action}`;
      out.push(rule.inverted ? `!${perm}` : perm);
    }
  }
  return out;
}

function matches(granted, wanted) {
  if (granted === '*' || granted === wanted) return true;
  if (granted.endsWith(':*')) return wanted.startsWith(granted.slice(0, -1));
  if (granted.startsWith('*:')) return wanted.endsWith(granted.slice(1));
  return false;
}

export function checkPermission(permissions, wanted) {
  const denied = permissions.filter((p) => p.startsWith('!')).map((p) => p.slice(1));
  if (denied.some((d) => matches(d, wanted))) return false;
  return permissions.some((p) => !p.startsWith('!') && matches(p, wanted));
}

export function normalizePermission(actionOrPerm, subject) {
  if (Array.isArray(actionOrPerm)) return `${actionOrPerm[1]}:${actionOrPerm[0]}`;
  return subject ? `${subject}:${actionOrPerm}` : String(actionOrPerm ?? '');
}

export function canFromPage(page, actionOrPerm, subject) {
  const wanted = normalizePermission(actionOrPerm, subject);
  return wanted !== '' && checkPermission(readPermissions(page), wanted);
}

export function useAbility() {
  let page = null;
  try {
    page = usePage();
  } catch {
    page = null;
  }
  const permissions = computed(() => readPermissions(page));
  const can = (actionOrPerm, subject) => {
    const wanted = normalizePermission(actionOrPerm, subject);
    return wanted !== '' && checkPermission(permissions.value, wanted);
  };
  const cannot = (actionOrPerm, subject) => !can(actionOrPerm, subject);
  const canAccessNav = (item) => {
    if (item?.permission) return can(item.permission);
    if (item?.subject) return can(item.action ?? 'read', item.subject);
    return true;
  };
  return { permissions, can, cannot, canAccessNav };
}
