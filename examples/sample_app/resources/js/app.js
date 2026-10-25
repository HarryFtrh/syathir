import { createApp, h } from 'vue';
import { createInertiaApp } from '@inertiajs/vue3';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const vuePages = import.meta.glob('./Pages/**/*.vue', { eager: true });
    if (vuePages[`./Pages/${name}.vue`]) {
      return vuePages[`./Pages/${name}.vue`];
    }
    const sveltePages = import.meta.glob('./Pages/**/*.svelte', { eager: true });
    if (sveltePages[`./Pages/${name}.svelte`]) {
      return sveltePages[`./Pages/${name}.svelte`];
    }
    throw new Error(`Component ${name} not found in ./Pages/ as .vue or .svelte`);
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .mount(el);
  },
});
