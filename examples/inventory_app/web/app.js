import { createApp, h } from 'vue';
import { createInertiaApp, router } from '@inertiajs/vue3';
import can from './directives/can';
import './app.css';

function readCookie(name) {
  const match = document.cookie.match(new RegExp('(?:^|; )' + name + '=([^;]*)'));
  return match ? decodeURIComponent(match[1]) : null;
}

router.on('before', event => {
  const token = readCookie('_syathir_csrf');
  if (token) {
    event.detail.visit.headers = {
      ...event.detail.visit.headers,
      'csrf-token': token,
    };
  }
});

createInertiaApp({
  resolve: name => {
    const modulePages = import.meta.glob('../src/modules/*/pages/**/*.vue', { eager: true });
    const globalPages = import.meta.glob('./pages/**/*.vue', { eager: true });
    const [mod, ...rest] = name.split('/');
    if (rest.length > 0) {
      const modSnake = mod.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase();
      const modKey = `../src/modules/${modSnake}/pages/${rest.join('/')}.vue`;
      if (modulePages[modKey]) return modulePages[modKey];
    }
    return globalPages[`./pages/${name}.vue`];
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .use(can)
      .mount(el);
  },
});
