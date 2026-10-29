//! Svelte 5 (Runes) component code generator for Syathir Inertia.js stack.
//!
//! Generates:
//! - `resources/js/Pages/<Model>/Index.svelte`: Data table listing with search & actions
//! - `resources/js/Pages/<Model>/Show.svelte`: Detailed view card with badges
//! - `resources/js/Pages/<Model>/Form.svelte`: Reactive Svelte 5 `$state` form with Inertia submission

use super::super::ir::{Field, Model, ResolvedType};
use super::rust::to_snake;
use super::sql::to_snake_plural;

fn to_title(s: &str) -> String {
    let mut words = Vec::new();
    for part in s.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            let capitalized = first.to_uppercase().collect::<String>() + chars.as_str();
            words.push(capitalized);
        }
    }
    words.join(" ")
}

fn is_editable_field(f: &Field) -> bool {
    !f.is_primary
        && f.name != "created_at"
        && f.name != "updated_at"
        && f.name != "deleted_at"
        && f.scope.is_none()
}

/// Generate `Index.svelte` data table page using Svelte 5 Runes (`$props()`, `$state()`).
pub fn generate_svelte_index(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);

    let mut headers = Vec::new();
    let mut cells = Vec::new();

    for f in &model.fields {
        if f.name == "deleted_at" || f.scope.is_some() {
            continue;
        }
        let col_title = to_title(&f.name);
        headers.push(format!(
            "          <th class=\"px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider\">{col_title}</th>"
        ));
        cells.push(format!(
            "            <td class=\"px-6 py-4 whitespace-nowrap text-sm text-gray-900\">{{item.{}}}</td>",
            f.name
        ));
    }

    format!(
        r#"<script lang="ts">
  import {{ router }} from '@inertiajs/svelte';
  import type {{ {name} }} from '../../types/{snake}';

  let {{ {plural} = undefined, items = [], search = '' }}: {{ {plural}?: {name}[]; items?: {name}[]; search?: string }} = $props();
  let rows = $derived({plural} ?? items);
  let query = $state(search);

  function handleSearch(e: Event) {{
    e.preventDefault();
    router.get('/{plural}', {{ q: query }}, {{ preserveState: true }});
  }}

  function handleDelete(id: number | string) {{
    if (confirm('Are you sure you want to delete this {name}?')) {{
      router.delete(`/{plural}/${{id}}`);
    }}
  }}
</script>

<div class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
  <div class="flex justify-between items-center mb-6">
    <h1 class="text-2xl font-bold text-gray-900">{title_plural}</h1>
    <a href="/{plural}/create" class="inline-flex items-center px-4 py-2 bg-indigo-600 text-white text-sm font-medium rounded-lg hover:bg-indigo-700">
      + New {name}
    </a>
  </div>

  <form onsubmit={{handleSearch}} class="mb-4 flex gap-2">
    <input
      type="search"
      bind:value={{query}}
      placeholder="Search {title_plural}..."
      class="block w-full max-w-sm rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
    />
    <button type="submit" class="px-4 py-2 bg-gray-100 text-gray-700 rounded-lg text-sm font-medium hover:bg-gray-200">
      Search
    </button>
  </form>

  <div class="bg-white shadow overflow-hidden sm:rounded-lg">
    <table class="min-w-full divide-y divide-gray-200">
      <thead class="bg-gray-50">
        <tr>
{headers}
          <th class="px-6 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Actions</th>
        </tr>
      </thead>
      <tbody class="bg-white divide-y divide-gray-200">
        {{#each rows as item (item.id)}}
          <tr>
{cells}
            <td class="px-6 py-4 whitespace-nowrap text-right text-sm font-medium space-x-2">
              <a href={{`/{plural}/${{item.id}}`}} class="text-indigo-600 hover:text-indigo-900">View</a>
              <a href={{`/{plural}/${{item.id}}/edit`}} class="text-amber-600 hover:text-amber-900">Edit</a>
              <button type="button" onclick={{() => handleDelete(item.id)}} class="text-red-600 hover:text-red-900">Delete</button>
            </td>
          </tr>
        {{/each}}
      </tbody>
    </table>
  </div>
</div>
"#,
        name = name,
        snake = to_snake(name),
        plural = plural,
        title_plural = title_plural,
        headers = headers.join("\n"),
        cells = cells.join("\n"),
    )
}

/// Generate `Show.svelte` detail page using Svelte 5 Runes (`$props()`).
pub fn generate_svelte_show(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    for f in &model.fields {
        if f.name == "deleted_at" || f.scope.is_some() {
            continue;
        }
        let label = to_title(&f.name);
        rows.push(format!(
            r#"        <div class="py-4 sm:py-5 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
          <dt class="text-sm font-medium text-gray-500">{label}</dt>
          <dd class="mt-1 text-sm text-gray-900 sm:mt-0 sm:col-span-2">{{item.{}}}</dd>
        </div>"#,
            f.name
        ));
    }

    format!(
        r#"<script lang="ts">
  import type {{ {name} }} from '../../types/{snake}';

  let {{ item }}: {{ item: {name} }} = $props();
</script>

<div class="max-w-4xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
  <div class="mb-6 flex justify-between items-center">
    <h1 class="text-2xl font-bold text-gray-900">{name} Details</h1>
    <a href="/{plural}" class="text-sm text-gray-600 hover:text-gray-900">&larr; Back to list</a>
  </div>

  <div class="bg-white shadow overflow-hidden sm:rounded-lg">
    <dl class="divide-y divide-gray-200">
{rows}
    </dl>
  </div>
</div>
"#,
        name = name,
        snake = snake,
        plural = plural,
        rows = rows.join("\n"),
    )
}

/// Generate `Form.svelte` create/edit form using Svelte 5 Runes (`$props()`, `$state()`).
pub fn generate_svelte_form(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let mut state_inits = Vec::new();
    let mut inputs = Vec::new();

    for f in &model.fields {
        if !is_editable_field(f) {
            continue;
        }
        let default_val = match &f.field_type {
            ResolvedType::Boolean => "false".to_string(),
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double => "0".to_string(),
            ResolvedType::Enum { variants, .. } => variants
                .first()
                .map(|v| format!("'{v}'"))
                .unwrap_or_else(|| "''".to_string()),
            _ => "''".to_string(),
        };
        state_inits.push(format!("    {0}: item?.{0} ?? {default_val},", f.name));

        let label = to_title(&f.name);
        if let ResolvedType::Enum { variants, .. } = &f.field_type {
            let options = variants
                .iter()
                .map(|v| format!(r#"          <option value="{v}">{v}</option>"#))
                .collect::<Vec<_>>()
                .join("\n");
            inputs.push(format!(
                r#"      <div>
        <label for="{0}" class="block text-sm font-medium text-gray-700">{label}</label>
        <select id="{0}" bind:value={{form.{0}}} class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border">
{options}
        </select>
        {{#if errors.{0}}}
          <p class="mt-1 text-sm text-red-600">{{errors.{0}}}</p>
        {{/if}}
      </div>"#,
                f.name
            ));
            continue;
        }

        let input_type = match &f.field_type {
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double => "number",
            ResolvedType::Boolean => "checkbox",
            ResolvedType::DateTime => "datetime-local",
            _ => "text",
        };

        if input_type == "checkbox" {
            inputs.push(format!(
                r#"      <div class="flex items-center gap-2">
        <input id="{0}" type="checkbox" bind:checked={{form.{0}}} class="rounded border-gray-300 text-indigo-600 focus:ring-indigo-500" />
        <label for="{0}" class="text-sm font-medium text-gray-700">{label}</label>
      </div>"#,
                f.name
            ));
        } else {
            inputs.push(format!(
                r#"      <div>
        <label for="{0}" class="block text-sm font-medium text-gray-700">{label}</label>
        <input id="{0}" type="{input_type}" bind:value={{form.{0}}} class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border" />
        {{#if errors.{0}}}
          <p class="mt-1 text-sm text-red-600">{{errors.{0}}}</p>
        {{/if}}
      </div>"#,
                f.name
            ));
        }
    }

    format!(
        r#"<script lang="ts">
  import {{ router }} from '@inertiajs/svelte';
  import type {{ {name} }} from '../../types/{snake}';

  let {{ item = null, errors = {{}} }}: {{ item?: Partial<{name}> | null; errors?: Record<string, string> }} = $props();

  let form = $state({{
{state_inits}
  }});

  function handleSubmit(e: Event) {{
    e.preventDefault();
    if (item?.id) {{
      router.put(`/{plural}/${{item.id}}`, form);
    }} else {{
      router.post('/{plural}', form);
    }}
  }}
</script>

<div class="max-w-3xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
  <h1 class="text-2xl font-bold text-gray-900 mb-6">{{item?.id ? 'Edit' : 'Create'}} {name}</h1>
  <form onsubmit={{handleSubmit}} class="space-y-6 bg-white shadow sm:rounded-lg p-6">
{inputs}
    <div class="flex justify-end gap-3">
      <a href="/{plural}" class="px-4 py-2 border border-gray-300 rounded-lg text-sm font-medium text-gray-700 hover:bg-gray-50">Cancel</a>
      <button type="submit" class="px-4 py-2 bg-indigo-600 text-white rounded-lg text-sm font-medium hover:bg-indigo-700">Save</button>
    </div>
  </form>
</div>
"#,
        name = name,
        snake = snake,
        plural = plural,
        state_inits = state_inits.join("\n"),
        inputs = inputs.join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::{generate_from_schema, parser, validate, GeneratorOptions};

    #[test]
    fn test_svelte5_codegen_outputs_runes_and_crud() {
        let src = r#"
            model Product {
                id Id @primary
                name String(120)
                price Decimal(12, 2)
                is_active Boolean @default(true)
            }
        "#;
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let model = &ir.models[0];

        let index = generate_svelte_index(model);
        assert!(index.contains("$props()"));
        assert!(index.contains("$state("));
        assert!(index.contains("@inertiajs/svelte"));

        let show = generate_svelte_show(model);
        assert!(show.contains("Product Details"));

        let form = generate_svelte_form(model);
        assert!(form.contains("bind:value={form.name}"));
        assert!(form.contains("bind:checked={form.is_active}"));
    }

    #[test]
    fn test_generate_from_schema_writes_svelte_files_when_package_json_has_svelte() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "syathir_svelte_codegen_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        std::fs::write(
            tmp_dir.join("package.json"),
            r#"{"dependencies": {"@inertiajs/svelte": "^2.0.0", "svelte": "^5.0.0"}}"#,
        )
        .unwrap();

        let schema_path = tmp_dir.join("schema.syathir");
        std::fs::write(
            &schema_path,
            r#"
            model Invoice {
                id Id @primary
                number String(64)
                paid Boolean @default(false)
            }
            "#,
        )
        .unwrap();

        let opts = GeneratorOptions {
            dialect: "postgres".to_string(),
            inertia: true,
            factories: false,
            api_only: false,
            modular: false,
            flutter: false,
            stubs_dir: None,
        };

        let files = generate_from_schema(&schema_path, &tmp_dir, &opts).unwrap();
        assert!(files.iter().any(|p| p.ends_with("Index.svelte")));
        assert!(files.iter().any(|p| p.ends_with("Show.svelte")));
        assert!(files.iter().any(|p| p.ends_with("Form.svelte")));
        assert!(tmp_dir.join("resources/js/Pages/Invoice/Index.svelte").exists());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
