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
    const pages = import.meta.glob('./pages/**/*.vue', { eager: true });
    return pages[`./pages/${name}.vue`];
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .use(can)
      .mount(el);
  },
});
