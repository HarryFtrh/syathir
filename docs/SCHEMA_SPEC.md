# Syathir Language Specification (v0.1.0)
**The Single Source of Truth for Schema Definition & Artifact Generation**

---

## 1. Overview & Architectural Philosophy

`.syathir` is a domain-neutral, declarative schema definition language designed specifically for the Syathir Application Framework. It serves as the single source of truth for:
1. **SQL DDL Migrations** (PostgreSQL & SQLite)
2. **Domain Models** (implementing `syathir::orm::Model`)
3. **HTTP Input DTOs** (with split `Create` and `Update` contracts implementing `syathir::validation::FormRequest`)
4. **API Resources** (implementing `syathir::resource::Resource`)

### Compiler Pipeline
```text
Source (`.syathir`)
  ↓
Lexer (Tokens + Span)
  ↓
Parser
  ↓
Syntax AST (Domain-neutral syntax tree)
  ↓
Resolver & Symbol Table (Indexed ModelId & FieldId)
  ↓
Semantic IR (Validated Intermediate Representation)
  ├── SQL Codegen (via SqlDialect trait)
  └── Rust Codegen (Models, Create/Update DTOs, Resources)
```

---

## 2. Lexical Rules & Syntax

### 2.1 Comments
Single-line comments begin with `//` and continue to the end of the line. Comments are considered trivia and are skipped during lexing.
```syathir
// This is a comment
model User {
    id id @primary // inline comment
}
```

### 2.2 Identifiers
- Model names must follow `PascalCase` (e.g., `Product`, `OrderItem`, `UserSession`).
- Field names must follow `snake_case` (e.g., `id`, `user_id`, `created_at`).
- Keywords: `model`.

### 2.3 Numbers & Literals
- **Integers**: `42`, `-10`, `0`.
- **Floating-point**: `3.14`, `0.0`.
- **Strings**: Enclosed in double quotes `"..."` or single quotes `'...'` with standard escape sequence support (`\n`, `\t`, `\"`, `\\`).
- **Booleans**: `true` or `false`.
- **Special Keywords**: `now` (current timestamp), `null`.

---

## 3. Primitive Types

| DSL Type | Syntax | SQLite Mapping | PostgreSQL Mapping | Rust Type |
|---|---|---|---|---|
| `id` | `id` | `INTEGER` | `BIGINT` / `BIGSERIAL` | `i64` |
| `string` | `string` or `string(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `String` |
| `text` | `text` | `TEXT` | `TEXT` | `String` |
| `int` | `int` or `integer` | `INTEGER` | `BIGINT` | `i64` |
| `decimal` | `decimal` or `decimal(P, S)` | `DECIMAL(12, 2)` / `DECIMAL(P, S)` | `NUMERIC(12, 2)` / `NUMERIC(P, S)` | `f64` |
| `bool` | `bool` or `boolean` | `INTEGER` (0 / 1) | `BOOLEAN` | `bool` |
| `datetime` | `datetime` or `timestamp` | `TEXT` (ISO-8601) | `TIMESTAMPTZ` | `String` |

### Optional Modifier (`?`)
Appending `?` to any type marks the field as nullable in database DDL (`NULL`) and wraps the type in `Option<T>` in the Rust domain model.
```syathir
description text?
avatar_url  string(255)?
```

---

## 4. Attributes & Metadata

Attributes begin with `@` and are classified into three distinct categories:

### 4.1 Database Constraints
- `@primary`: Marks the field as the primary key of the model. (Only 1 primary key is permitted per model).
- `@autoincrement`: Marks the primary key as automatically incrementing (`AUTOINCREMENT` in SQLite, `BIGSERIAL` in Postgres). Valid only on `id` or `int` primary keys.
- `@unique`: Generates a `UNIQUE` constraint on the column.
- `@index`: Generates an index `CREATE INDEX IF NOT EXISTS idx_{table}_{field} ON {table} ({field});`.
- `@references(Model.field [, on_delete="action"])`: Creates a Foreign Key constraint:
  ```sql
  FOREIGN KEY (category_id) REFERENCES categories(id) ON DELETE CASCADE
  ```
  *Constraint*: Local field type must match the referenced target field type.

### 4.2 Validation Constraints
- `@min(val)`: Range validation. Generated as `#[validate(range(min = val))]` in Request DTOs.
- `@max(val)`: Length or numeric validation. Generated as `#[validate(length(max = val))]` in Request DTOs.
- `@email`: Formats email validation. Generated as `#[validate(email)]` in Request DTOs.

### 4.3 Value Metadata
- `@default(value)`: Database default value. Supported expressions:
  - `@default(0)`
  - `@default(19.99)`
  - `@default("pending")`
  - `@default(true)`
  - `@default(now)` (valid only on `datetime` fields)
  - `@default(null)` (valid only on optional `?` fields)

---

## 5. Standard Error Codes (`E0001` .. `E0304`)

The compiler emits rustc-grade visual diagnostics with structured error codes:

| Code | Severity | Description | Actionable Guidance |
|---|---|---|---|
| `E0001` | Error | Syntax Error | Check unclosed braces, unexpected tokens, or malformed strings. |
| `E0101` | Error | Duplicate Model Definition | A model with this name was already defined in the schema. |
| `E0102` | Error | Duplicate Field Definition | A field with this name already exists in the same model. |
| `E0201` | Error | Unknown Referenced Model | The target model specified in `@references(Target.field)` does not exist. |
| `E0202` | Error | Unknown Referenced Field | The target field specified in `@references(Target.field)` does not exist in target model. |
| `E0203` | Error | Incompatible Foreign Key Type | Local field type does not match target referenced field type (e.g. `string` referencing `id`). |
| `E0301` | Error | Invalid Default Value | Default value literal type does not match field type (e.g. `@default(now)` on `string`). |
| `E0302` | Error | Invalid Autoincrement Constraint | `@autoincrement` was applied to a non-primary or non-numeric field. |
| `E0303` | Error | Multiple Primary Keys | More than one `@primary` attribute defined on a single model. |
| `E0304` | Error | Incompatible Constraint | Constraint is invalid for the field type (e.g. `@min` on a text field). |

---

## 6. Code Generation Contracts

### 6.1 Split Request DTOs
1. **`Create<Model>Request`**:
   - Omits primary keys and timestamps (`created_at`, `updated_at`).
   - Required fields are strictly required (`pub name: String`).
   - Non-empty validation (`length(min = 1)`) enforced for required strings.
2. **`Update<Model>Request`**:
   - All updateable fields wrapped in `Option<T>` (`pub name: Option<String>`).
   - Validations applied conditionally when field is supplied, supporting HTTP PATCH partial updates.

### 6.2 Deterministic Compilation
The code generator guarantees byte-identical output for identical schema AST inputs. File naming timestamps are assigned exclusively at the CLI runner layer.

---

## 7. CLI Reference

```bash
# Verify schema syntax and semantic integrity
syathir schema check [--schema schema.syathir]

# Compile schema into SQL migrations and Rust artifacts
syathir schema generate [--schema schema.syathir] [--path .] [--dialect sqlite|postgres]

# Developer shortcut alias
syathir generate
```
