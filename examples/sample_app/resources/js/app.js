import { createApp, h } from 'vue';
import { createInertiaApp } from '@inertiajs/vue3';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const vuePages = import.meta.glob('./Pages/**/*.vue', { eager: true });
    if (vuePages[`./Pages/${name}.vue`]) {
      return vuePages[`./Pages/${name}.vue`];
    }
    throw new Error(`Component ${name} not found in ./Pages/ as .vue`);
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .mount(el);
  },
});
