import { canFromPage } from '../composables/useAbility';

// Note: Prefer `const { can } = useAbility()` with `v-if="can('delete', 'product')"` in Vue 3
// so unauthorized elements are not mounted into the DOM at all. This directive reads
// `binding.instance?.$page` safely outside `setup()` for quick show/hide UX.
function apply(el, binding) {
  const value = binding.value;
  const page = binding.instance?.$page;
  const allowed = Array.isArray(value)
    ? canFromPage(page, value)
    : typeof value === 'string' && canFromPage(page, value);
  if (allowed) {
    el.style.removeProperty('display');
    el.removeAttribute('aria-hidden');
  } else {
    el.style.display = 'none';
    el.setAttribute('aria-hidden', 'true');
  }
}

export const vCan = { mounted: apply, updated: apply };

export default {
  install(app) {
    app.directive('can', vCan);
    app.config.globalProperties.$can = function (perm, subject) {
      return canFromPage(this?.$page, perm, subject);
    };
  },
};
