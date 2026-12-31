use super::super::ir::{Model, ResolvedType};
use super::rust::to_snake;
use super::sql::to_snake_plural;
use super::{
    is_editable_field_for_model, is_model_scope_field, is_sensitive_secret_field, resolve_pk_name,
    to_title,
};

fn resolve_svelte_pk_name(model: &Model) -> String {
    resolve_pk_name(model)
}

pub fn generate_svelte_index(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);
    let pk_name = resolve_svelte_pk_name(model);

    let mut headers = Vec::new();
    let mut cells = Vec::new();

    for f in &model.fields {
        if f.name == "deleted_at"
            || is_model_scope_field(model, f)
            || is_sensitive_secret_field(&f.name)
        {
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
      router.delete(`/{plural}/${{encodeURIComponent(String(id))}}`);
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
        {{#each rows as item (item.{pk_name})}}
          <tr>
{cells}
            <td class="px-6 py-4 whitespace-nowrap text-right text-sm font-medium space-x-2">
              <a href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`}} class="text-indigo-600 hover:text-indigo-900">View</a>
              <a href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}} class="text-amber-600 hover:text-amber-900">Edit</a>
              <button type="button" onclick={{() => handleDelete(item.{pk_name})}} class="text-red-600 hover:text-red-900">Delete</button>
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
        pk_name = pk_name,
        headers = headers.join("\n"),
        cells = cells.join("\n"),
    )
}

pub fn generate_svelte_show(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    for f in &model.fields {
        if f.name == "deleted_at"
            || is_model_scope_field(model, f)
            || is_sensitive_secret_field(&f.name)
        {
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

pub fn generate_svelte_form(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);
    let pk_name = resolve_svelte_pk_name(model);

    let mut state_inits = Vec::new();
    let mut inputs = Vec::new();

    for f in &model.fields {
        if !is_editable_field_for_model(model, f) {
            continue;
        }
        let default_val = match &f.field_type {
            ResolvedType::Boolean => "false".to_string(),
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => "0".to_string(),
            ResolvedType::Enum { variants, .. } => variants
                .first()
                .map_or_else(|| "''".to_string(), |v| format!("'{v}'")),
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
            | ResolvedType::Double
            | ResolvedType::Id => "number",
            ResolvedType::Boolean => "checkbox",
            ResolvedType::DateTime => "datetime-local",
            _ => "text",
        };
        let step_attr = if matches!(
            f.field_type,
            ResolvedType::Decimal(_) | ResolvedType::Double
        ) {
            r#" step="any""#
        } else {
            ""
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
        <input id="{0}" type="{input_type}"{step_attr} bind:value={{form.{0}}} class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border" />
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
    if (item?.{pk_name}) {{
      router.put(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`, form);
    }} else {{
      router.post('/{plural}', form);
    }}
  }}
</script>

<div class="max-w-3xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
  <h1 class="text-2xl font-bold text-gray-900 mb-6">{{item?.{pk_name} ? 'Edit' : 'Create'}} {name}</h1>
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
        pk_name = pk_name,
        state_inits = state_inits.join("\n"),
        inputs = inputs.join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::{generate_from_schema, parser, validate, GeneratorOptions};
    use super::*;

    #[test]
    fn test_svelte5_codegen_outputs_runes_and_crud() {
        let src = r"
            model Product {
                id Id @primary
                name String(120)
                price Decimal(12, 2)
                is_active Boolean @default(true)
            }
        ";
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
            r"
            model Invoice {
                id Id @primary
                number String(64)
                paid Boolean @default(false)
            }
            ",
        )
        .unwrap();

        let opts = GeneratorOptions {
            dialect: "postgres".to_string(),
            inertia: true,
            factories: false,
            api_only: false,
            modular: false,
            flutter: false,
            sql_migrations: false,
            stubs_dir: None,
        };

        let files = generate_from_schema(&schema_path, &tmp_dir, &opts).unwrap();
        assert!(files.iter().any(|p| p.ends_with("Index.svelte")));
        assert!(files.iter().any(|p| p.ends_with("Show.svelte")));
        assert!(files.iter().any(|p| p.ends_with("Form.svelte")));
        assert!(tmp_dir.join("web/pages/Invoice/Index.svelte").exists());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_svelte_excludes_sensitive_fields_and_encodes_route_ids() {
        let src = r"
            model Account {
                id Id @primary
                email String(255)
                password String(255)
                refresh_token String(255)
                role String(32)
                permissions Text
            }
        ";
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let model = &ir.models[0];

        let index = generate_svelte_index(model);
        let show = generate_svelte_show(model);
        let form = generate_svelte_form(model);

        for view in [&index, &show, &form] {
            assert!(!view.contains("password"));
            assert!(!view.contains("refresh_token"));
        }
        assert!(!form.contains("for=\"role\""));
        assert!(!form.contains("for=\"permissions\""));
        assert!(index.contains("encodeURIComponent(String(id))"));
        assert!(index.contains("encodeURIComponent(String(item.id))"));
        assert!(form.contains("encodeURIComponent(String(item.id))"));
    }
}
