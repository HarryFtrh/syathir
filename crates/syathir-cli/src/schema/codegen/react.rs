//! React 18+ (TypeScript `.tsx`) component code generator for Syathir Inertia.js stack.
//!
//! Generates:
//! - `resources/js/Pages/<Model>/Index.tsx`: Data table listing with search & actions
//! - `resources/js/Pages/<Model>/Show.tsx`: Detailed view card with badges
//! - `resources/js/Pages/<Model>/Form.tsx`: Reactive `useForm` form with Inertia submission

use super::super::ir::{Enum, Field, Model, ResolvedType, Schema};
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
        && f.name != "tenant_id"
        && f.name != "location_id"
}

fn field_to_ts_type(field: &Field) -> String {
    let base = match &field.field_type {
        ResolvedType::Id
        | ResolvedType::Int
        | ResolvedType::BigInt
        | ResolvedType::Decimal(_)
        | ResolvedType::Double => "number".to_string(),
        ResolvedType::String(_)
        | ResolvedType::Text
        | ResolvedType::DateTime
        | ResolvedType::Uuid => "string".to_string(),
        ResolvedType::Boolean => "boolean".to_string(),
        ResolvedType::Json => "Record<string, unknown>".to_string(),
        ResolvedType::Bytes => "number[]".to_string(),
        ResolvedType::Enum { variants, .. } => {
            if variants.is_empty() {
                "string".to_string()
            } else {
                variants
                    .iter()
                    .map(|v| format!("'{v}'"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
        }
    };
    if field.optional {
        format!("{base} | null")
    } else {
        base
    }
}

/// Generate all React `.tsx` Inertia pages (`Index.tsx`, `Show.tsx`, `Form.tsx`) for every model in the schema.
#[allow(dead_code)]
pub fn generate_pages(ir: &Schema) -> Vec<(String, String)> {
    let mut pages = Vec::new();
    for model in &ir.models {
        let name = &model.name;
        pages.push((
            format!("resources/js/Pages/{name}/Index.tsx"),
            generate_react_index(model),
        ));
        pages.push((
            format!("resources/js/Pages/{name}/Show.tsx"),
            generate_react_show(model),
        ));
        pages.push((
            format!("resources/js/Pages/{name}/Form.tsx"),
            generate_react_form(model, &ir.enums),
        ));
    }
    pages
}

/// Generate `Index.tsx` data table page for React + Inertia.js.
pub fn generate_react_index(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);

    let mut headers = Vec::new();
    let mut cells = Vec::new();
    let mut interface_fields = Vec::new();

    for f in &model.fields {
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!("  {}{}: {};", f.name, opt, field_to_ts_type(f)));

        if f.name == "deleted_at" || f.scope.is_some() {
            continue;
        }
        let col_title = to_title(&f.name);
        headers.push(format!(
            "              <th className=\"px-6 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider\">{col_title}</th>"
        ));
        cells.push(format!(
            "                <td className=\"px-6 py-4 whitespace-nowrap text-sm text-gray-900\">{{String(item.{} ?? '')}}</td>",
            f.name
        ));
    }

    format!(
        r#"import React, {{ useState }} from 'react';
import {{ Link, router }} from '@inertiajs/react';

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
      router.delete(`/{plural}/${{id}}`);
    }}
  }};

  return (
    <div className="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
      <div className="flex justify-between items-center mb-6">
        <h1 className="text-2xl font-bold text-gray-900">{title_plural}</h1>
        <Link
          href="/{plural}/create"
          className="inline-flex items-center px-4 py-2 bg-indigo-600 text-white text-sm font-medium rounded-lg hover:bg-indigo-700"
        >
          + New {name}
        </Link>
      </div>

      <form onSubmit={{handleSearch}} className="mb-4 flex gap-2">
        <input
          type="search"
          value={{query}}
          onChange={{(e) => setQuery(e.target.value)}}
          placeholder="Search {title_plural}..."
          className="block w-full max-w-sm rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
        />
        <button
          type="submit"
          className="px-4 py-2 bg-gray-100 text-gray-700 rounded-lg text-sm font-medium hover:bg-gray-200"
        >
          Search
        </button>
      </form>

      <div className="bg-white shadow overflow-hidden sm:rounded-lg">
        <table className="min-w-full divide-y divide-gray-200">
          <thead className="bg-gray-50">
            <tr>
{headers}
              <th className="px-6 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Actions</th>
            </tr>
          </thead>
          <tbody className="bg-white divide-y divide-gray-200">
            {{rows.map((item) => (
              <tr key={{String(item.id)}}>
{cells}
                <td className="px-6 py-4 whitespace-nowrap text-right text-sm font-medium space-x-2">
                  <Link href={{`/{plural}/${{item.id}}`}} className="text-indigo-600 hover:text-indigo-900">View</Link>
                  <Link href={{`/{plural}/${{item.id}}/edit`}} className="text-amber-600 hover:text-amber-900">Edit</Link>
                  <button
                    type="button"
                    onClick={{() => handleDelete(item.id)}}
                    className="text-red-600 hover:text-red-900"
                  >
                    Delete
                  </button>
                </td>
              </tr>
            ))}}
          </tbody>
        </table>
      </div>
    </div>
  );
}}
"#,
        name = name,
        plural = plural,
        title_plural = title_plural,
        interface_fields = interface_fields.join("\n"),
        headers = headers.join("\n"),
        cells = cells.join("\n"),
    )
}

/// Generate `Show.tsx` detail page for React + Inertia.js.
pub fn generate_react_show(model: &Model) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    let mut interface_fields = Vec::new();
    for f in &model.fields {
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!("  {}{}: {};", f.name, opt, field_to_ts_type(f)));

        if f.name == "deleted_at" || f.scope.is_some() {
            continue;
        }
        let label = to_title(&f.name);
        rows.push(format!(
            r#"          <div className="py-4 sm:py-5 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
            <dt className="text-sm font-medium text-gray-500">{label}</dt>
            <dd className="mt-1 text-sm text-gray-900 sm:mt-0 sm:col-span-2">{{String(item.{} ?? '')}}</dd>
          </div>"#,
            f.name
        ));
    }

    format!(
        r#"import React from 'react';
import {{ Link }} from '@inertiajs/react';

export interface {name} {{
{interface_fields}
}}

interface ShowProps {{
  item: {name};
}}

export default function Show({{ item }}: ShowProps) {{
  return (
    <div className="max-w-4xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
      <div className="mb-6 flex justify-between items-center">
        <h1 className="text-2xl font-bold text-gray-900">{name} Details</h1>
        <Link href="/{plural}" className="text-sm text-gray-600 hover:text-gray-900">&larr; Back to list</Link>
      </div>

      <div className="bg-white shadow overflow-hidden sm:rounded-lg">
        <dl className="divide-y divide-gray-200">
{rows}
        </dl>
      </div>
    </div>
  );
}}
"#,
        name = name,
        plural = plural,
        interface_fields = interface_fields.join("\n"),
        rows = rows.join("\n"),
    )
}

/// Generate `Form.tsx` create/edit form page for React + Inertia.js.
pub fn generate_react_form(model: &Model, enums: &[Enum]) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);

    let mut form_inits = Vec::new();
    let mut inputs = Vec::new();
    let mut interface_fields = Vec::new();

    for f in &model.fields {
        let opt = if f.optional { "?" } else { "" };
        interface_fields.push(format!("  {}{}: {};", f.name, opt, field_to_ts_type(f)));

        if !is_editable_field(f) {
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
                .map(|v| format!("'{v}'"))
                .unwrap_or_else(|| "''".to_string()),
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
                .map(|e| e.variants.as_slice())
                .unwrap_or(resolved_variants.as_slice());
            let options = variant_list
                .iter()
                .map(|v| format!(r#"            <option value="{v}">{v}</option>"#))
                .collect::<Vec<_>>()
                .join("\n");
            inputs.push(format!(
                r#"        <div>
          <label htmlFor="{0}" className="block text-sm font-medium text-gray-700">{label}</label>
          <select
            id="{0}"
            value={{data.{0}}}
            onChange={{(e) => setData('{0}', e.target.value as any)}}
            className="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          >
{options}
          </select>
          {{errors.{0} && <p className="mt-1 text-sm text-red-600">{{errors.{0}}}</p>}}
        </div>"#,
                f.name
            ));
            continue;
        }

        match &f.field_type {
            ResolvedType::Boolean => {
                inputs.push(format!(
                    r#"        <div className="flex items-center gap-2">
          <input
            id="{0}"
            type="checkbox"
            checked={{Boolean(data.{0})}}
            onChange={{(e) => setData('{0}', e.target.checked)}}
            className="rounded border-gray-300 text-indigo-600 focus:ring-indigo-500"
          />
          <label htmlFor="{0}" className="text-sm font-medium text-gray-700">{label}</label>
        </div>"#,
                    f.name
                ));
            }
            ResolvedType::Text => {
                inputs.push(format!(
                    r#"        <div>
          <label htmlFor="{0}" className="block text-sm font-medium text-gray-700">{label}</label>
          <textarea
            id="{0}"
            rows={{3}}
            value={{String(data.{0} ?? '')}}
            onChange={{(e) => setData('{0}', e.target.value)}}
            className="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          {{errors.{0} && <p className="mt-1 text-sm text-red-600">{{errors.{0}}}</p>}}
        </div>"#,
                    f.name
                ));
            }
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => {
                inputs.push(format!(
                    r#"        <div>
          <label htmlFor="{0}" className="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{0}"
            type="number"
            value={{Number(data.{0} ?? 0)}}
            onChange={{(e) => setData('{0}', Number(e.target.value))}}
            className="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          {{errors.{0} && <p className="mt-1 text-sm text-red-600">{{errors.{0}}}</p>}}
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
          <label htmlFor="{0}" className="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{0}"
            type="{input_type}"
            value={{String(data.{0} ?? '')}}
            onChange={{(e) => setData('{0}', e.target.value)}}
            className="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          {{errors.{0} && <p className="mt-1 text-sm text-red-600">{{errors.{0}}}</p>}}
        </div>"#,
                    f.name
                ));
            }
        }
    }

    format!(
        r#"import React from 'react';
import {{ useForm, Link }} from '@inertiajs/react';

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
    if (item?.id) {{
      put(`/{plural}/${{item.id}}`);
    }} else {{
      post('/{plural}');
    }}
  }};

  return (
    <div className="max-w-3xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
      <h1 className="text-2xl font-bold text-gray-900 mb-6">{{item?.id ? 'Edit' : 'Create'}} {name}</h1>
      <form onSubmit={{handleSubmit}} className="space-y-6 bg-white shadow sm:rounded-lg p-6">
{inputs}
        <div className="flex justify-end gap-3">
          <Link
            href="/{plural}"
            className="px-4 py-2 border border-gray-300 rounded-lg text-sm font-medium text-gray-700 hover:bg-gray-50"
          >
            Cancel
          </Link>
          <button
            type="submit"
            disabled={{processing}}
            className="px-4 py-2 bg-indigo-600 text-white rounded-lg text-sm font-medium hover:bg-indigo-700 disabled:opacity-50"
          >
            Save
          </button>
        </div>
      </form>
    </div>
  );
}}
"#,
        name = name,
        plural = plural,
        interface_fields = interface_fields.join("\n"),
        form_inits = form_inits.join("\n"),
        inputs = inputs.join("\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::{parser, validate};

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

        let pages = generate_pages(&ir);
        assert_eq!(pages.len(), 3);
        assert!(pages.iter().any(|(p, _)| p.ends_with("Index.tsx")));
        assert!(pages.iter().any(|(p, _)| p.ends_with("Show.tsx")));
        assert!(pages.iter().any(|(p, _)| p.ends_with("Form.tsx")));

        let (_, index_tsx) = pages.iter().find(|(p, _)| p.ends_with("Index.tsx")).unwrap();
        assert!(index_tsx.contains("@inertiajs/react"));
        assert!(index_tsx.contains("export interface Order"));
        assert!(index_tsx.contains("orders?: Order[]"));

        let (_, form_tsx) = pages.iter().find(|(p, _)| p.ends_with("Form.tsx")).unwrap();
        assert!(form_tsx.contains("useForm("));
        assert!(form_tsx.contains("<select"));
        assert!(form_tsx.contains("<option value=\"Pending\">Pending</option>"));
        assert!(form_tsx.contains("<option value=\"Paid\">Paid</option>"));
    }
}
