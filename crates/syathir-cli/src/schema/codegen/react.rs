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
      router.delete(`/{plural}/${{encodeURIComponent(String(id))}}`);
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
              <tr key={{String(item.{pk_name})}}>
{cells}
                <td className="px-6 py-4 whitespace-nowrap text-right text-sm font-medium space-x-2">
                  <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`}} className="text-indigo-600 hover:text-indigo-900">View</Link>
                  <Link href={{`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}/edit`}} className="text-amber-600 hover:text-amber-900">Edit</Link>
                  <button
                    type="button"
                    onClick={{() => handleDelete(item.{pk_name})}}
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
        pk_name = pk_name,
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
          <label htmlFor="{0}" className="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{0}"
            type="number"{step_line}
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
    if (item?.{pk_name}) {{
      put(`/{plural}/${{encodeURIComponent(String(item.{pk_name}))}}`);
    }} else {{
      post('/{plural}');
    }}
  }};

  return (
    <div className="max-w-3xl mx-auto py-8 px-4 sm:px-6 lg:px-8">
      <h1 className="text-2xl font-bold text-gray-900 mb-6">{{item?.{pk_name} ? 'Edit' : 'Create'}} {name}</h1>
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
