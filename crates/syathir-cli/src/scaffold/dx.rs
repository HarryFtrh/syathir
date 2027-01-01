use anyhow::Result;
use std::fs;
use std::path::Path;

use super::vexa::VexaTemplate;

/// Writes backend & editor DX files (`.editorconfig`, `rustfmt.toml`, `.vscode/extensions.json`,
/// `.vscode/settings.json`) tailored to the selected frontend/API mode.
pub(super) fn write_workspace_dx(
    root: &Path,
    is_api: bool,
    is_svelte: bool,
    is_react: bool,
    vexa_template: Option<VexaTemplate>,
) -> Result<()> {
    fs::write(
        root.join(".editorconfig"),
        r"root = true

[*]
charset = utf-8
end_of_line = lf
insert_final_newline = true
trim_trailing_whitespace = true
indent_style = space
indent_size = 2

[*.rs]
indent_size = 4

[*.sql]
indent_size = 4

[*.md]
trim_trailing_whitespace = false
",
    )?;

    fs::write(
        root.join("rustfmt.toml"),
        "edition = \"2021\"\nnewline_style = \"Unix\"\n",
    )?;

    let vscode_dir = root.join(".vscode");
    fs::create_dir_all(&vscode_dir)?;

    let is_vue_family = (!is_api && !is_svelte && !is_react && vexa_template.is_none())
        || vexa_template == Some(VexaTemplate::Vue);
    let is_svelte_family = is_svelte || vexa_template == Some(VexaTemplate::Svelte);

    let mut recs = vec![
        "rust-lang.rust-analyzer",
        "tamasfe.even-better-toml",
        "serayuzgur.crates",
        "editorconfig.editorconfig",
    ];
    if !is_api {
        recs.push("dbaeumer.vscode-eslint");
        recs.push("esbenp.prettier-vscode");
        recs.push("bradlc.vscode-tailwindcss");
    }
    if is_vue_family {
        recs.push("Vue.volar");
    }
    if is_svelte_family {
        recs.push("svelte.svelte-vscode");
    }

    let extensions_json = serde_json::json!({
        "recommendations": recs
    });
    fs::write(
        vscode_dir.join("extensions.json"),
        format!("{}\n", serde_json::to_string_pretty(&extensions_json)?),
    )?;

    let settings_json = if is_api {
        serde_json::json!({
            "editor.formatOnSave": true,
            "rust-analyzer.check.command": "clippy",
            "[rust]": {
                "editor.defaultFormatter": "rust-lang.rust-analyzer"
            }
        })
    } else if is_svelte_family {
        serde_json::json!({
            "editor.formatOnSave": true,
            "editor.defaultFormatter": "esbenp.prettier-vscode",
            "rust-analyzer.check.command": "clippy",
            "[rust]": {
                "editor.defaultFormatter": "rust-lang.rust-analyzer"
            },
            "[svelte]": {
                "editor.defaultFormatter": "svelte.svelte-vscode"
            }
        })
    } else {
        serde_json::json!({
            "editor.formatOnSave": true,
            "editor.defaultFormatter": "esbenp.prettier-vscode",
            "rust-analyzer.check.command": "clippy",
            "[rust]": {
                "editor.defaultFormatter": "rust-lang.rust-analyzer"
            }
        })
    };
    fs::write(
        vscode_dir.join("settings.json"),
        format!("{}\n", serde_json::to_string_pretty(&settings_json)?),
    )?;

    Ok(())
}

/// Writes Inertia frontend TypeScript, ESLint 10 flat config, Prettier, and Knip config files.
pub(super) fn write_inertia_tooling(
    root: &Path,
    is_svelte: bool,
    is_react: bool,
    has_vexa_ui: bool,
) -> Result<()> {
    write_inertia_tsconfig(root, is_svelte, is_react, has_vexa_ui)?;
    write_inertia_prettier(root, is_svelte)?;
    write_inertia_eslint(root, is_svelte, is_react)?;
    write_inertia_knip(root, is_svelte, is_react, has_vexa_ui)?;
    Ok(())
}

fn write_inertia_tsconfig(
    root: &Path,
    is_svelte: bool,
    is_react: bool,
    has_vexa_ui: bool,
) -> Result<()> {
    let jsx_line = if is_react {
        "    \"jsx\": \"react-jsx\",\n"
    } else if !is_svelte {
        "    \"jsx\": \"preserve\",\n"
    } else {
        ""
    };
    let paths_block = if is_svelte && has_vexa_ui {
        "      \"@/*\": [\"./web/*\"],\n      \"#lib/*\": [\"./web/lib/*\"]"
    } else {
        "      \"@/*\": [\"./web/*\"]"
    };
    let include_block = if is_react {
        "[\"web/**/*.js\", \"web/**/*.ts\", \"web/**/*.d.ts\", \"web/**/*.tsx\"]"
    } else if is_svelte {
        "[\"web/**/*.js\", \"web/**/*.ts\", \"web/**/*.d.ts\", \"web/**/*.svelte\"]"
    } else {
        "[\"web/**/*.js\", \"web/**/*.ts\", \"web/**/*.d.ts\", \"web/**/*.vue\"]"
    };

    fs::write(
        root.join("tsconfig.json"),
        format!(
            r#"{{
  "compilerOptions": {{
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "isolatedModules": true,
    "verbatimModuleSyntax": true,
    "allowJs": true,
{jsx_line}    "paths": {{
{paths_block}
    }}
  }},
  "include": {include_block}
}}
"#
        ),
    )?;

    let env_dts = if !is_svelte && !is_react {
        "/// <reference types=\"vite/client\" />\n\ndeclare module '*.vue' {\n  import type { DefineComponent } from 'vue';\n  const component: DefineComponent<Record<string, unknown>, Record<string, unknown>, unknown>;\n  export default component;\n}\n"
    } else {
        "/// <reference types=\"vite/client\" />\n"
    };
    fs::write(root.join("web/env.d.ts"), env_dts)?;
    Ok(())
}

fn write_inertia_prettier(root: &Path, is_svelte: bool) -> Result<()> {
    let prettierrc = if is_svelte {
        r#"{
  "semi": true,
  "singleQuote": true,
  "printWidth": 100,
  "trailingComma": "es5",
  "plugins": ["prettier-plugin-svelte"],
  "overrides": [{ "files": "*.svelte", "options": { "parser": "svelte" } }]
}
"#
    } else {
        r#"{
  "semi": true,
  "singleQuote": true,
  "printWidth": 100,
  "trailingComma": "es5"
}
"#
    };
    fs::write(root.join(".prettierrc"), prettierrc)?;
    fs::write(
        root.join(".prettierignore"),
        concat!(
            "target/\n",
            "node_modules/\n",
            "public/build/\n",
            "dist/\n",
            ".svelte-kit/\n",
            "coverage/\n",
            "Cargo.lock\n",
            "bun.lock\n",
            "package-lock.json\n",
            "pnpm-lock.yaml\n",
            ".syathir.lock\n",
        ),
    )?;
    Ok(())
}

fn write_inertia_knip(
    root: &Path,
    is_svelte: bool,
    is_react: bool,
    has_vexa_ui: bool,
) -> Result<()> {
    let (entry, project) = if is_react {
        (
            vec!["web/app.tsx", "web/pages/**/*.{ts,tsx}"],
            vec!["web/**/*.{js,ts,jsx,tsx}"],
        )
    } else if is_svelte {
        (
            vec!["web/app.js", "web/pages/**/*.svelte"],
            vec!["web/**/*.{js,ts,svelte}"],
        )
    } else {
        (
            vec!["web/app.js", "web/pages/**/*.vue"],
            vec!["web/**/*.{js,ts,vue}"],
        )
    };

    let mut ignore = vec!["web/env.d.ts"];
    if has_vexa_ui {
        if is_svelte {
            ignore.push("web/lib/components/**");
            ignore.push("web/lib/stores/**");
            ignore.push("web/lib/utils/**");
        } else {
            ignore.push("web/components/**");
            ignore.push("web/utils/**");
        }
    }

    let knip_json = serde_json::json!({
        "$schema": "./node_modules/knip/schema.json",
        "entry": entry,
        "project": project,
        "ignore": ignore
    });
    fs::write(
        root.join("knip.json"),
        format!("{}\n", serde_json::to_string_pretty(&knip_json)?),
    )?;
    Ok(())
}

fn write_inertia_eslint(root: &Path, is_svelte: bool, is_react: bool) -> Result<()> {
    let eslint_cfg = if is_svelte {
        r"import js from '@eslint/js';
import globals from 'globals';
import tseslint from 'typescript-eslint';
import svelte from 'eslint-plugin-svelte';

export default [
  { ignores: ['target/**', 'node_modules/**', 'public/build/**'] },
  { languageOptions: { globals: { ...globals.browser } } },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...svelte.configs.recommended,
  {
    files: ['web/**/*.svelte'],
    languageOptions: {
      parserOptions: {
        parser: tseslint.parser,
      },
    },
  },
];
"
    } else if is_react {
        r"import js from '@eslint/js';
import globals from 'globals';
import tseslint from 'typescript-eslint';
import reactHooks from 'eslint-plugin-react-hooks';

export default [
  { ignores: ['target/**', 'node_modules/**', 'public/build/**'] },
  { languageOptions: { globals: { ...globals.browser } } },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ['web/**/*.{ts,tsx,js,jsx}'],
    plugins: { 'react-hooks': reactHooks },
    rules: {
      ...reactHooks.configs.recommended.rules,
    },
  },
];
"
    } else {
        r"import js from '@eslint/js';
import globals from 'globals';
import tseslint from 'typescript-eslint';
import vue from 'eslint-plugin-vue';

export default [
  { ignores: ['target/**', 'node_modules/**', 'public/build/**'] },
  { languageOptions: { globals: { ...globals.browser } } },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...vue.configs['flat/recommended'],
  {
    files: ['web/**/*.vue'],
    languageOptions: {
      parserOptions: {
        parser: tseslint.parser,
      },
    },
    rules: {
      'vue/multi-word-component-names': 'off',
      'vue/prop-name-casing': 'off',
      'vue/max-attributes-per-line': 'off',
      'vue/singleline-html-element-content-newline': 'off',
      'vue/html-self-closing': 'off',
      'vue/attributes-order': 'off',
      'vue/html-indent': 'off',
      'vue/html-closing-bracket-newline': 'off',
    },
  },
];
"
    };
    fs::write(root.join("eslint.config.js"), eslint_cfg)?;
    Ok(())
}
