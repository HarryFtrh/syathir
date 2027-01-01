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
            "            <th class=\"whitespace-nowrap px-5 py-3 text-left text-xs font-semibold uppercase tracking-wider text-zinc-400\">{col_title}</th>"
        ));
        cells.push(format!(
            "              <td class=\"whitespace-nowrap px-5 py-3.5 text-sm text-zinc-200\">{{item.{}}}</td>",
            f.name
        ));
    }

    let col_count = headers.len() + 1;

    format!(
        r#"<script lang="ts">
  import {{ Link, router }} from '@inertiajs/svelte';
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

<svelte:head>
  <title>{title_plural} — Syathir</title>
</svelte:head>

<div class="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
  <div class="mx-auto max-w-6xl space-y-6">
    <div class="flex flex-wrap items-center justify-between gap-4">
      <h1 class="bg-gradient-to-b from-white via-zinc-100 to-amber-100/80 bg-clip-text text-2xl font-bold tracking-tight text-transparent">{title_plural}</h1>
      <Link href="/{plural}/create" class="inline-flex items-center rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-5 py-2.5 text-sm font-semibold text-zinc-950 shadow-[inset_0_1px_0_rgba(255,255,255,0.5),0_10px_24px_-8px_rgba(251,191,36,0.5)] transition-all hover:-translate-y-px hover:brightness-105">
        + New {name}
      </Link>
    </div>

    <form onsubmit={{handleSearch}} class="flex flex-col gap-2.5 rounded-2xl border border-white/[0.08] bg-white/[0.025] p-4 backdrop-blur-md sm:flex-row sm:items-center">
      <input
        type="search"
        bind:value={{query}}
        placeholder="Search {title_plural}..."
        class="block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20 sm:max-w-sm"
      />
      <button type="submit" class="cursor-pointer rounded-full border border-white/[0.14] bg-white/[0.05] px-4 py-2 text-sm font-medium text-zinc-200 transition-colors hover:bg-white/[0.1]">
        Search
      </button>
    </form>

    <div class="overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.025] backdrop-blur-md">
      <div class="overflow-x-auto">
        <table class="min-w-full divide-y divide-white/[0.08]">
          <thead class="bg-black/40">
            <tr>
{headers}
              <th class="whitespace-nowrap px-5 py-3 text-right text-xs font-semibold uppercase tracking-wider text-zinc-400">Actions</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-white/[0.06]">
            {{#if rows.length === 0}}
              <tr>
                <td colspan="{col_count}" class="px-5 py-12 text-center text-sm text-zinc-500">No {plural} found.</td>
              </tr>
            {{:else}}
              {{#each rows as item (item.{pk_name})}}
                <tr class="transition-colors hover:bg-white/[0.03]">
{cells}
                  <td class="whitespace-nowrap px-5 py-3.5 text-right text-sm font-medium space-x-3">
                    <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`}} class="text-zinc-300 transition-colors hover:text-white">View</Link>
                    <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}} class="text-amber-300 transition-colors hover:text-amber-200">Edit</Link>
                    <button type="button" onclick={{() => handleDelete(item.{pk_name})}} class="cursor-pointer text-rose-400 transition-colors hover:text-rose-300">Delete</button>
                  </td>
                </tr>
              {{/each}}
            {{/if}}
          </tbody>
        </table>
      </div>
    </div>
  </div>
</div>
"#,
        name = name,
        snake = to_snake(name),
        plural = plural,
        title_plural = title_plural,
        pk_name = pk_name,
        col_count = col_count,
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
            r#"        <div class="px-5 py-3.5 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
          <dt class="text-xs font-medium uppercase tracking-wider text-zinc-400">{label}</dt>
          <dd class="mt-1 text-sm text-zinc-100 sm:col-span-2 sm:mt-0">{{item.{}}}</dd>
        </div>"#,
            f.name
        ));
    }

    let pk_name = resolve_svelte_pk_name(model);

    format!(
        r#"<script lang="ts">
  import {{ Link, router }} from '@inertiajs/svelte';
  import type {{ {name} }} from '../../types/{snake}';

  let {{ item }}: {{ item: {name} }} = $props();

  function handleDelete() {{
    if (confirm('Are you sure you want to delete this {name}?')) {{
      router.delete(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`);
    }}
  }}
</script>

<svelte:head>
  <title>{name} Details — Syathir</title>
</svelte:head>

<div class="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
  <div class="mx-auto max-w-4xl space-y-6">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <Link href="/{plural}" class="text-sm text-zinc-400 transition-colors hover:text-amber-200">&larr; Back to {plural}</Link>
      <div class="flex items-center gap-2.5">
        <Link
          href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}}
          class="rounded-full border border-white/[0.14] bg-white/[0.04] px-4 py-1.5 text-xs font-medium text-zinc-200 transition-all hover:border-amber-300/35 hover:bg-white/[0.09] hover:text-amber-100"
        >
          Edit
        </Link>
        <button
          type="button"
          onclick={{handleDelete}}
          class="cursor-pointer rounded-full border border-rose-400/30 bg-rose-500/15 px-4 py-1.5 text-xs font-medium text-rose-200 transition-all hover:bg-rose-500/25"
        >
          Delete
        </button>
      </div>
    </div>

    <div class="overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.025] backdrop-blur-md">
      <div class="border-b border-white/[0.08] px-5 py-5 sm:px-6">
        <h1 class="text-lg font-bold text-white">{name} Details</h1>
        <p class="mt-1 font-mono text-xs text-zinc-400">Record #{{item.{pk_name}}}</p>
      </div>
      <dl class="divide-y divide-white/[0.06]">
{rows}
      </dl>
    </div>
  </div>
</div>
"#,
        name = name,
        snake = snake,
        plural = plural,
        pk_name = pk_name,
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
        <label for="{0}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
        <select id="{0}" bind:value={{form.{0}}} class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/55 px-3.5 py-2.5 text-sm text-zinc-100 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20">
{options}
        </select>
        {{#if errors.{0}}}
          <p class="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>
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

        if matches!(f.field_type, ResolvedType::Text) {
            inputs.push(format!(
                r#"      <div>
        <label for="{0}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
        <textarea id="{0}" rows="3" bind:value={{form.{0}}} class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"></textarea>
        {{#if errors.{0}}}
          <p class="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>
        {{/if}}
      </div>"#,
                f.name
            ));
            continue;
        }

        if input_type == "checkbox" {
            inputs.push(format!(
                r#"      <div class="flex items-center gap-2.5">
        <input id="{0}" type="checkbox" bind:checked={{form.{0}}} class="h-4 w-4 rounded border-white/20 bg-black/50 accent-amber-400" />
        <label for="{0}" class="text-sm font-medium text-zinc-300">{label}</label>
      </div>"#,
                f.name
            ));
        } else {
            inputs.push(format!(
                r#"      <div>
        <label for="{0}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
        <input id="{0}" type="{input_type}"{step_attr} bind:value={{form.{0}}} class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20" />
        {{#if errors.{0}}}
          <p class="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>
        {{/if}}
      </div>"#,
                f.name
            ));
        }
    }

    format!(
        r#"<script lang="ts">
  import {{ Link, router }} from '@inertiajs/svelte';
  import type {{ {name} }} from '../../types/{snake}';

  let {{ item = null, errors = {{}} }}: {{ item?: Partial<{name}> | null; errors?: Record<string, string> }} = $props();
  let submitting = $state(false);

  let form = $state({{
{state_inits}
  }});

  function handleSubmit(e: Event) {{
    e.preventDefault();
    submitting = true;
    const opts = {{ onFinish: () => (submitting = false) }};
    if (item?.{pk_name}) {{
      router.put(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`, form, opts);
    }} else {{
      router.post('/{plural}', form, opts);
    }}
  }}
</script>

<svelte:head>
  <title>{{item?.{pk_name} ? 'Edit' : 'Create'}} {name} — Syathir</title>
</svelte:head>

<div class="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
  <div class="mx-auto max-w-2xl space-y-6">
    <h1 class="text-2xl font-bold text-white">{{item?.{pk_name} ? 'Edit' : 'Create'}} {name}</h1>
    <form onsubmit={{handleSubmit}} class="space-y-5 rounded-2xl border border-white/[0.09] bg-white/[0.03] p-5 backdrop-blur-xl sm:p-8">
{inputs}
      <div class="flex flex-wrap justify-end gap-3 border-t border-white/[0.08] pt-5">
        <Link href="/{plural}" class="rounded-full border border-white/[0.14] bg-white/[0.04] px-4 py-2 text-sm font-medium text-zinc-200 transition-all hover:bg-white/[0.09]">Cancel</Link>
        <button type="submit" disabled={{submitting}} class="cursor-pointer rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-5 py-2 text-sm font-semibold text-zinc-950 shadow-[inset_0_1px_0_rgba(255,255,255,0.5),0_10px_24px_-8px_rgba(251,191,36,0.5)] transition-all hover:-translate-y-px hover:brightness-105 disabled:opacity-50">{{submitting ? 'Saving…' : 'Save'}}</button>
      </div>
    </form>
  </div>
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
