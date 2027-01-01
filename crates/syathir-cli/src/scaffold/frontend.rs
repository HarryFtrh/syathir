use std::fs;
use std::path::Path;

use anyhow::Result;

pub(super) fn scaffold_frontend_pages(root: &Path, is_svelte: bool, is_react: bool) -> Result<()> {
    let res_js = root.join("web");
    let res_pages = res_js.join("pages");
    let res_css = res_js.clone();
    fs::create_dir_all(&res_js)?;
    fs::create_dir_all(&res_pages)?;
    fs::create_dir_all(&res_css)?;

    fs::write(res_css.join("app.css"), "@import \"tailwindcss\";\n")?;

    if is_svelte {
        fs::write(
            res_js.join("app.js"),
            r"import { createInertiaApp, router } from '@inertiajs/svelte';
import { mount } from 'svelte';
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
    const pages = import.meta.glob('./pages/**/*.svelte', { eager: true });
    return pages[`./pages/${name}.svelte`];
  },
  setup({ el, App, props }) {
    mount(App, { target: el, props });
  },
});
",
        )?;
        super::ui_kit::write_svelte_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.svelte"),
            include_str!("templates/Welcome.svelte"),
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.svelte"),
            include_str!("templates/Dashboard.svelte"),
        )?;

        fs::write(
            res_auth.join("Login.svelte"),
            include_str!("templates/Login.svelte"),
        )?;
    } else if is_react {
        let react_app_entry = r"import React from 'react';
import { createRoot } from 'react-dom/client';
import { createInertiaApp, router } from '@inertiajs/react';
import './app.css';

function readCookie(name: string): string | null {
  const match = document.cookie.match(new RegExp('(?:^|; )' + name + '=([^;]*)'));
  return match ? decodeURIComponent(match[1]) : null;
}

router.on('before', (event) => {
  const token = readCookie('_syathir_csrf');
  if (token) {
    event.detail.visit.headers = {
      ...event.detail.visit.headers,
      'csrf-token': token,
    };
  }
});

createInertiaApp({
  resolve: (name) => {
    const pages = import.meta.glob<{ default: React.ComponentType }>('./pages/**/*.tsx', {
      eager: true,
    });
    return pages[`./pages/${name}.tsx`];
  },
  setup({ el, App, props }) {
    createRoot(el).render(<App {...props} />);
  },
});
";
        fs::write(res_js.join("app.tsx"), react_app_entry)?;
        super::ui_kit::write_react_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.tsx"),
            include_str!("templates/Welcome.tsx"),
        )?;
        fs::write(
            res_pages.join("Welcome.css"),
            include_str!("templates/Welcome.css"),
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.tsx"),
            include_str!("templates/Dashboard.tsx"),
        )?;

        fs::write(
            res_auth.join("Login.tsx"),
            include_str!("templates/Login.tsx"),
        )?;
    } else {
        fs::write(
            res_js.join("app.js"),
            r"import { createApp, h } from 'vue';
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
",
        )?;
        super::vue_kit::write_vue_kit(&res_js)?;

        fs::write(
            res_pages.join("Welcome.vue"),
            include_str!("templates/Welcome.vue"),
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.vue"),
            include_str!("templates/Dashboard.vue"),
        )?;

        fs::write(
            res_auth.join("Login.vue"),
            include_str!("templates/Login.vue"),
        )?;
    }

    Ok(())
}
