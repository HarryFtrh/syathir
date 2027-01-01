use super::super::ir::{Enum, Model, ResolvedType};
use super::sql::to_snake_plural;
use super::{
    field_to_ts_type, is_editable_field_for_model, is_model_scope_field, is_sensitive_secret_field,
    resolve_pk_name, to_title,
};

fn resolve_react_pk_name(model: &Model) -> String {
    resolve_pk_name(model)
}

pub fn generate_react_index(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);
    let pk_name = resolve_react_pk_name(model);

    let mut headers = Vec::new();
    let mut cells = Vec::new();
    let mut interface_fields = Vec::new();

    for f in &model.fields {
        if is_sensitive_secret_field(&f.name) {
            continue;
        }
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!(
            "  {}{}: {};",
            f.name,
            opt,
            field_to_ts_type(f, false)
        ));

        if f.name == "deleted_at" || is_model_scope_field(model, f) {
            continue;
        }
        let col_title = to_title(&f.name);
        headers.push(format!(
            "                <th className=\"whitespace-nowrap px-5 py-3 text-left text-xs font-semibold uppercase tracking-wider text-zinc-400\">{col_title}</th>"
        ));
        cells.push(format!(
            "                  <td className=\"whitespace-nowrap px-5 py-3.5 text-sm text-zinc-200\">{{String(item.{} ?? '')}}</td>",
            f.name
        ));
    }

    let col_count = headers.len() + 1;

    format!(
        r#"import React, {{ useState }} from 'react';
import {{ Head, Link, router }} from '@inertiajs/react';

export interface {name} {{
{interface_fields}
}}

interface IndexProps {{
  {plural}?: {name}[];
  items?: {name}[];
  search?: string;
}}

export default function Index({{ {plural}, items = [], search = '' }}: IndexProps) {{
  const rows = {plural} ?? items;
  const [query, setQuery] = useState(search);

  const handleSearch = (e: React.FormEvent) => {{
    e.preventDefault();
    router.get('/{plural}', {{ q: query }}, {{ preserveState: true }});
  }};

  const handleDelete = (id: number | string) => {{
    if (window.confirm('Are you sure you want to delete this {name}?')) {{
      router.delete(`/{plural}/${{encodeURIComponent(String(id))}}`);
    }}
  }};

  return (
    <>
      <Head title="{title_plural} — Syathir" />
      <div className="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
        <div className="mx-auto max-w-6xl space-y-6">
          <div className="flex flex-wrap items-center justify-between gap-4">
            <h1 className="bg-gradient-to-b from-white via-zinc-100 to-amber-100/80 bg-clip-text text-2xl font-bold tracking-tight text-transparent">{title_plural}</h1>
            <Link
              href="/{plural}/create"
              className="inline-flex items-center rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-5 py-2.5 text-sm font-semibold text-zinc-950 shadow-[inset_0_1px_0_rgba(255,255,255,0.5),0_10px_24px_-8px_rgba(251,191,36,0.5)] transition-all hover:-translate-y-px hover:brightness-105"
            >
              + New {name}
            </Link>
          </div>

          <form onSubmit={{handleSearch}} className="flex flex-col gap-2.5 rounded-2xl border border-white/[0.08] bg-white/[0.025] p-4 backdrop-blur-md sm:flex-row sm:items-center">
            <input
              type="search"
              value={{query}}
              onChange={{(e) => setQuery(e.target.value)}}
              placeholder="Search {title_plural}..."
              className="block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20 sm:max-w-sm"
            />
            <button
              type="submit"
              className="cursor-pointer rounded-full border border-white/[0.14] bg-white/[0.05] px-4 py-2 text-sm font-medium text-zinc-200 transition-colors hover:bg-white/[0.1]"
            >
              Search
            </button>
          </form>

          <div className="overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.025] backdrop-blur-md">
            <div className="overflow-x-auto">
              <table className="min-w-full divide-y divide-white/[0.08]">
                <thead className="bg-black/40">
                  <tr>
{headers}
                    <th className="whitespace-nowrap px-5 py-3 text-right text-xs font-semibold uppercase tracking-wider text-zinc-400">Actions</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-white/[0.06]">
                  {{rows.length === 0 ? (
                    <tr>
                      <td colSpan={{{col_count}}} className="px-5 py-12 text-center text-sm text-zinc-500">
                        No {plural} found.
                      </td>
                    </tr>
                  ) : (
                    rows.map((item) => (
                      <tr key={{String(item.{pk_name})}} className="transition-colors hover:bg-white/[0.03]">
{cells}
                        <td className="whitespace-nowrap px-5 py-3.5 text-right text-sm font-medium space-x-3">
                          <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`}} className="text-zinc-300 transition-colors hover:text-white">View</Link>
                          <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}} className="text-amber-300 transition-colors hover:text-amber-200">Edit</Link>
                          <button
                            type="button"
                            onClick={{() => handleDelete(item.{pk_name})}}
                            className="cursor-pointer text-rose-400 transition-colors hover:text-rose-300"
                          >
                            Delete
                          </button>
                        </td>
                      </tr>
                    ))
                  )}}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      </div>
    </>
  );
}}
"#,
        name = name,
        plural = plural,
        title_plural = title_plural,
        pk_name = pk_name,
        col_count = col_count,
        interface_fields = interface_fields.join("\n"),
        headers = headers.join("\n"),
        cells = cells.join("\n"),
    )
}

pub fn generate_react_show(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    let mut interface_fields = Vec::new();
    for f in &model.fields {
        if is_sensitive_secret_field(&f.name) {
            continue;
        }
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!(
            "  {}{}: {};",
            f.name,
            opt,
            field_to_ts_type(f, false)
        ));

        if f.name == "deleted_at" || is_model_scope_field(model, f) {
            continue;
        }
        let label = to_title(&f.name);
        rows.push(format!(
            r#"          <div className="px-5 py-3.5 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
            <dt className="text-xs font-medium uppercase tracking-wider text-zinc-400">{label}</dt>
            <dd className="mt-1 text-sm text-zinc-100 sm:col-span-2 sm:mt-0">{{String(item.{} ?? '')}}</dd>
          </div>"#,
            f.name
        ));
    }

    let pk_name = resolve_react_pk_name(model);

    format!(
        r#"import React from 'react';
import {{ Head, Link, router }} from '@inertiajs/react';

export interface {name} {{
{interface_fields}
}}

interface ShowProps {{
  item: {name};
}}

export default function Show({{ item }}: ShowProps) {{
  const handleDelete = () => {{
    if (window.confirm('Are you sure you want to delete this {name}?')) {{
      router.delete(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`);
    }}
  }};

  return (
    <>
      <Head title="{name} Details — Syathir" />
      <div className="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
        <div className="mx-auto max-w-4xl space-y-6">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Link href="/{plural}" className="text-sm text-zinc-400 transition-colors hover:text-amber-200">&larr; Back to {plural}</Link>
            <div className="flex items-center gap-2.5">
              <Link
                href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}}
                className="rounded-full border border-white/[0.14] bg-white/[0.04] px-4 py-1.5 text-xs font-medium text-zinc-200 transition-all hover:border-amber-300/35 hover:bg-white/[0.09] hover:text-amber-100"
              >
                Edit
              </Link>
              <button
                type="button"
                onClick={{handleDelete}}
                className="cursor-pointer rounded-full border border-rose-400/30 bg-rose-500/15 px-4 py-1.5 text-xs font-medium text-rose-200 transition-all hover:bg-rose-500/25"
              >
                Delete
              </button>
            </div>
          </div>

          <div className="overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.025] backdrop-blur-md">
            <div className="border-b border-white/[0.08] px-5 py-5 sm:px-6">
              <h1 className="text-lg font-bold text-white">{name} Details</h1>
              <p className="mt-1 font-mono text-xs text-zinc-400">Record #{{String(item.{pk_name} ?? '')}}</p>
            </div>
            <dl className="divide-y divide-white/[0.06]">
{rows}
            </dl>
          </div>
        </div>
      </div>
    </>
  );
}}
"#,
        name = name,
        plural = plural,
        pk_name = pk_name,
        interface_fields = interface_fields.join("\n"),
        rows = rows.join("\n"),
    )
}

pub fn generate_react_form(model: &Model, enums: &[Enum]) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let pk_name = resolve_react_pk_name(model);

    let mut form_inits = Vec::new();
    let mut inputs = Vec::new();
    let mut interface_fields = Vec::new();

    for f in &model.fields {
        if is_sensitive_secret_field(&f.name) {
            continue;
        }
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!(
            "  {}{}: {};",
            f.name,
            opt,
            field_to_ts_type(f, false)
        ));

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
            ResolvedType::Enum {
                name: enum_name,
                variants: resolved_variants,
            } => enums
                .iter()
                .find(|e| &e.name == enum_name)
                .and_then(|e| e.variants.first())
                .or_else(|| resolved_variants.first())
                .map_or_else(|| "''".to_string(), |v| format!("'{v}'")),
            _ => "''".to_string(),
        };
        form_inits.push(format!("    {0}: item?.{0} ?? {default_val},", f.name));

        let label = to_title(&f.name);
        if let ResolvedType::Enum {
            name: enum_name,
            variants: resolved_variants,
        } = &f.field_type
        {
            let variant_list = enums
                .iter()
                .find(|e| &e.name == enum_name)
                .map_or(resolved_variants.as_slice(), |e| e.variants.as_slice());
            let options = variant_list
                .iter()
                .map(|v| format!(r#"            <option value="{v}">{v}</option>"#))
                .collect::<Vec<_>>()
                .join("\n");
            inputs.push(format!(
                r#"        <div>
          <label htmlFor="{0}" className="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <select
            id="{0}"
            value={{data.{0}}}
            onChange={{(e) => setData('{0}', e.target.value as {name}['{0}'])}}
            className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/55 px-3.5 py-2.5 text-sm text-zinc-100 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          >
{options}
          </select>
          {{errors.{0} && <p className="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>}}
        </div>"#,
                f.name
            ));
            continue;
        }

        match &f.field_type {
            ResolvedType::Boolean => {
                inputs.push(format!(
                    r#"        <div className="flex items-center gap-2.5">
          <input
            id="{0}"
            type="checkbox"
            checked={{Boolean(data.{0})}}
            onChange={{(e) => setData('{0}', e.target.checked)}}
            className="h-4 w-4 rounded border-white/20 bg-black/50 accent-amber-400"
          />
          <label htmlFor="{0}" className="text-sm font-medium text-zinc-300">{label}</label>
        </div>"#,
                    f.name
                ));
            }
            ResolvedType::Text => {
                inputs.push(format!(
                    r#"        <div>
          <label htmlFor="{0}" className="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <textarea
            id="{0}"
            rows={{3}}
            value={{String(data.{0} ?? '')}}
            onChange={{(e) => setData('{0}', e.target.value)}}
            className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          {{errors.{0} && <p className="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>}}
        </div>"#,
                    f.name
                ));
            }
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => {
                let step_line = if matches!(
                    f.field_type,
                    ResolvedType::Decimal(_) | ResolvedType::Double
                ) {
                    "\n            step=\"any\""
                } else {
                    ""
                };
                inputs.push(format!(
                    r#"        <div>
          <label htmlFor="{0}" className="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <input
            id="{0}"
            type="number"{step_line}
            value={{Number(data.{0} ?? 0)}}
            onChange={{(e) => setData('{0}', Number(e.target.value))}}
            className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          {{errors.{0} && <p className="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>}}
        </div>"#,
                    f.name
                ));
            }
            _ => {
                let input_type = if matches!(f.field_type, ResolvedType::DateTime) {
                    "datetime-local"
                } else {
                    "text"
                };
                inputs.push(format!(
                    r#"        <div>
          <label htmlFor="{0}" className="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <input
            id="{0}"
            type="{input_type}"
            value={{String(data.{0} ?? '')}}
            onChange={{(e) => setData('{0}', e.target.value)}}
            className="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          {{errors.{0} && <p className="mt-1 text-xs text-rose-400">{{errors.{0}}}</p>}}
        </div>"#,
                    f.name
                ));
            }
        }
    }

    format!(
        r#"import React from 'react';
import {{ Head, useForm, Link }} from '@inertiajs/react';

export interface {name} {{
{interface_fields}
}}

interface FormProps {{
  item?: Partial<{name}> | null;
}}

export default function Form({{ item = null }}: FormProps) {{
  const {{ data, setData, post, put, processing, errors }} = useForm({{
{form_inits}
  }});

  const handleSubmit = (e: React.FormEvent) => {{
    e.preventDefault();
    if (item?.{pk_name}) {{
      put(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`);
    }} else {{
      post('/{plural}');
    }}
  }};

  return (
    <>
      <Head title={{`${{item?.{pk_name} ? 'Edit' : 'Create'}} {name} — Syathir`}} />
      <div className="min-h-dvh overflow-x-hidden bg-[#040509] px-4 py-6 text-zinc-100 antialiased sm:px-6 sm:py-8 lg:px-8">
        <div className="mx-auto max-w-2xl space-y-6">
          <h1 className="text-2xl font-bold text-white">{{item?.{pk_name} ? 'Edit' : 'Create'}} {name}</h1>
          <form onSubmit={{handleSubmit}} className="space-y-5 rounded-2xl border border-white/[0.09] bg-white/[0.03] p-5 backdrop-blur-xl sm:p-8">
{inputs}
            <div className="flex flex-wrap justify-end gap-3 border-t border-white/[0.08] pt-5">
              <Link
                href="/{plural}"
                className="rounded-full border border-white/[0.14] bg-white/[0.04] px-4 py-2 text-sm font-medium text-zinc-200 transition-all hover:bg-white/[0.09]"
              >
                Cancel
              </Link>
              <button
                type="submit"
                disabled={{processing}}
                className="cursor-pointer rounded-full bg-gradient-to-b from-amber-300 via-amber-400 to-amber-500 px-5 py-2 text-sm font-semibold text-zinc-950 shadow-[inset_0_1px_0_rgba(255,255,255,0.5),0_10px_24px_-8px_rgba(251,191,36,0.5)] transition-all hover:-translate-y-px hover:brightness-105 disabled:opacity-50"
              >
                {{processing ? 'Saving…' : 'Save'}}
              </button>
            </div>
          </form>
        </div>
      </div>
    </>
  );
}}
"#,
        name = name,
        plural = plural,
        pk_name = pk_name,
        interface_fields = interface_fields.join("\n"),
        form_inits = form_inits.join("\n"),
        inputs = inputs.join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::{parser, validate};
    use super::*;

    #[test]
    fn test_react_tsx_codegen_with_enums() {
        let src = r#"
            enum OrderStatus {
                Pending
                Paid
                Cancelled
            }

            model Order {
                id Id @primary
                customer String(120)
                total Decimal(12, 2)
                status OrderStatus @default("Pending")
            }
        "#;
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();

        let model = &ir.models[0];
        let index_tsx = generate_react_index(model);
        let show_tsx = generate_react_show(model);
        let form_tsx = generate_react_form(model, &ir.enums);
        assert!(index_tsx.contains("@inertiajs/react"));
        assert!(index_tsx.contains("export interface Order"));
        assert!(index_tsx.contains("orders?: Order[]"));
        assert!(show_tsx.contains("Order Details"));

        assert!(form_tsx.contains("useForm("));
        assert!(form_tsx.contains("<select"));
        assert!(form_tsx.contains("<option value=\"Pending\">Pending</option>"));
        assert!(form_tsx.contains("<option value=\"Paid\">Paid</option>"));
    }

    #[test]
    fn test_react_excludes_sensitive_fields_and_encodes_route_ids() {
        let src = r"
            model Account {
                id Id @primary
                email String(255)
                password_hash String(255)
                api_key String(128)
                role String(32)
                is_admin Boolean @default(false)
            }
        ";
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let model = &ir.models[0];

        let index_tsx = generate_react_index(model);
        let show_tsx = generate_react_show(model);
        let form_tsx = generate_react_form(model, &ir.enums);

        for view in [&index_tsx, &show_tsx, &form_tsx] {
            assert!(!view.contains("password_hash"));
            assert!(!view.contains("api_key"));
        }
        assert!(!form_tsx.contains("htmlFor=\"role\""));
        assert!(!form_tsx.contains("htmlFor=\"is_admin\""));
        assert!(index_tsx.contains("encodeURIComponent(String(id))"));
        assert!(index_tsx.contains("encodeURIComponent(String(item.id))"));
        assert!(form_tsx.contains("encodeURIComponent(String(item.id))"));
    }
}
