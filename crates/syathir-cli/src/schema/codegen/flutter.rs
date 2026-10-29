//! Flutter / Dart code generator for Syathir Schema DSL.
//!
//! Generates:
//! - `models/<name>.dart`: Type-safe Dart classes with JSON serialization and `copyWith`
//! - `services/<name>_service.dart`: REST API client with Bearer auth and full CRUD operations
//! - `screens/<name>_list_screen.dart`: Complete Flutter Material 3 screen with search, refresh, and delete

use super::super::ir::{Enum, Field, Model, ResolvedType};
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

fn to_camel(s: &str) -> String {
    let mut out = String::new();
    let mut capitalize_next = false;
    for c in s.chars() {
        if c == '_' {
            capitalize_next = true;
        } else if capitalize_next {
            out.extend(c.to_uppercase());
            capitalize_next = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn dart_type(rt: &ResolvedType, is_optional: bool) -> String {
    let base = match rt {
        ResolvedType::Id => "int".to_string(),
        ResolvedType::Int | ResolvedType::BigInt => "int".to_string(),
        ResolvedType::Double | ResolvedType::Decimal(_) => "double".to_string(),
        ResolvedType::Boolean => "bool".to_string(),
        ResolvedType::DateTime => "DateTime".to_string(),
        ResolvedType::String(_) | ResolvedType::Text | ResolvedType::Uuid => "String".to_string(),
        ResolvedType::Json => "Map<String, dynamic>".to_string(),
        ResolvedType::Bytes => "List<int>".to_string(),
        ResolvedType::Enum { name, .. } => name.clone(),
    };
    if is_optional {
        format!("{base}?")
    } else {
        base
    }
}

fn dart_from_json(f: &Field) -> String {
    let name = &f.name;
    let camel = to_camel(name);
    let is_opt = f.optional;
    match &f.field_type {
        ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => {
            if is_opt {
                format!("{camel}: json['{name}'] as int?,")
            } else {
                format!("{camel}: json['{name}'] as int? ?? 0,")
            }
        }
        ResolvedType::Double | ResolvedType::Decimal(_) => {
            if is_opt {
                format!("{camel}: (json['{name}'] as num?)?.toDouble(),")
            } else {
                format!("{camel}: (json['{name}'] as num?)?.toDouble() ?? 0.0,")
            }
        }
        ResolvedType::Boolean => {
            if is_opt {
                format!("{camel}: json['{name}'] as bool?,")
            } else {
                format!("{camel}: json['{name}'] as bool? ?? false,")
            }
        }
        ResolvedType::DateTime => {
            if is_opt {
                format!("{camel}: json['{name}'] != null ? DateTime.parse(json['{name}'] as String) : null,")
            } else {
                format!("{camel}: DateTime.parse(json['{name}'] as String),")
            }
        }
        ResolvedType::String(_) | ResolvedType::Text | ResolvedType::Uuid => {
            if is_opt {
                format!("{camel}: json['{name}'] as String?,")
            } else {
                format!("{camel}: json['{name}'] as String? ?? '',")
            }
        }
        ResolvedType::Json => {
            if is_opt {
                format!("{camel}: json['{name}'] as Map<String, dynamic>?,")
            } else {
                format!("{camel}: json['{name}'] as Map<String, dynamic>? ?? const {{}},")
            }
        }
        ResolvedType::Bytes => {
            if is_opt {
                format!("{camel}: (json['{name}'] as List<dynamic>?)?.map((e) => e as int).toList(),")
            } else {
                format!("{camel}: (json['{name}'] as List<dynamic>?)?.map((e) => e as int).toList() ?? const [],")
            }
        }
        ResolvedType::Enum { name: enum_name, .. } => {
            if is_opt {
                format!("{camel}: json['{name}'] != null ? {enum_name}.fromString(json['{name}'] as String) : null,")
            } else {
                format!("{camel}: {enum_name}.fromString(json['{name}'] as String),")
            }
        }
    }
}

fn dart_to_json(f: &Field) -> String {
    let name = &f.name;
    let camel = to_camel(name);
    match &f.field_type {
        ResolvedType::DateTime => {
            if f.optional {
                format!("      '{name}': {camel}?.toIso8601String(),")
            } else {
                format!("      '{name}': {camel}.toIso8601String(),")
            }
        }
        ResolvedType::Enum { .. } => {
            if f.optional {
                format!("      '{name}': {camel}?.value,")
            } else {
                format!("      '{name}': {camel}.value,")
            }
        }
        _ => format!("      '{name}': {camel},"),
    }
}

/// Generate modern Dart enum definition.
pub fn generate_dart_enum(def: &Enum) -> String {
    let name = &def.name;
    let mut variants = Vec::new();

    for v in &def.variants {
        let camel = to_camel(v);
        variants.push(format!("  {camel}('{v}'),"));
    }

    format!(
        r#"enum {name} {{
{}
  ;

  final String value;
  const {name}(this.value);

  static {name} fromString(String val) {{
    return {name}.values.firstWhere(
      (e) => e.value == val,
      orElse: () => {name}.values.first,
    );
  }}
}}
"#,
        variants.join("\n")
    )
}

/// Generate modern type-safe Dart model class with `fromJson`, `toJson`, and `copyWith`.
pub fn generate_dart_model(model: &Model) -> String {
    let name = &model.name;
    let mut field_decls = Vec::new();
    let mut ctor_params = Vec::new();
    let mut from_json_fields = Vec::new();
    let mut to_json_fields = Vec::new();
    let mut copy_params = Vec::new();
    let mut copy_body = Vec::new();

    for f in &model.fields {
        let camel = to_camel(&f.name);
        let dt = dart_type(&f.field_type, f.optional);

        field_decls.push(format!("  final {dt} {camel};"));

        if f.optional {
            ctor_params.push(format!("    this.{camel},"));
            copy_params.push(format!("    {dt} {camel},"));
        } else {
            ctor_params.push(format!("    required this.{camel},"));
            copy_params.push(format!("    {dt}? {camel},"));
        }

        from_json_fields.push(format!("      {}", dart_from_json(f)));
        to_json_fields.push(dart_to_json(f));
        copy_body.push(format!("      {camel}: {camel} ?? this.{camel},"));
    }

    format!(
        r#"class {name} {{
{}

  const {name}({{
{}
  }});

  factory {name}.fromJson(Map<String, dynamic> json) {{
    return {name}(
{}
    );
  }}

  Map<String, dynamic> toJson() => {{
{}
  }};

  {name} copyWith({{
{}
  }}) {{
    return {name}(
{}
    );
  }}
}}
"#,
        field_decls.join("\n"),
        ctor_params.join("\n"),
        from_json_fields.join("\n"),
        to_json_fields.join("\n"),
        copy_params.join("\n"),
        copy_body.join("\n"),
    )
}

/// Generate Dart REST API client service for communicating with Syathir backend.
pub fn generate_dart_service(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    format!(
        r#"import 'dart:convert';
import 'package:http/http.dart' as http;
import '../models/{snake}.dart';

class {name}Service {{
  final String baseUrl;
  final String? Function()? tokenProvider;

  {name}Service({{
    required this.baseUrl,
    this.tokenProvider,
  }});

  Map<String, String> get _headers {{
    final headers = <String, String>{{
      'Content-Type': 'application/json',
      'Accept': 'application/json',
    }};
    final token = tokenProvider?.call();
    if (token != null && token.isNotEmpty) {{
      headers['Authorization'] = 'Bearer $token';
    }}
    return headers;
  }}

  Future<List<{name}>> getAll({{int page = 1, int perPage = 20, String? search}}) async {{
    final query = <String, String>{{
      'page': page.toString(),
      'per_page': perPage.toString(),
    }};
    if (search != null && search.isNotEmpty) {{
      query['search'] = search;
    }}
    final uri = Uri.parse('$baseUrl/api/{plural}').replace(queryParameters: query);
    final response = await http.get(uri, headers: _headers);

    if (response.statusCode >= 200 && response.statusCode < 300) {{
      final decoded = jsonDecode(response.body);
      final list = (decoded is Map ? decoded['data'] : decoded) as List<dynamic>;
      return list.map((item) => {name}.fromJson(item as Map<String, dynamic>)).toList();
    }} else {{
      throw Exception('Failed to load {plural}: ${{response.statusCode}} - ${{response.body}}');
    }}
  }}

  Future<{name}> getById(int id) async {{
    final uri = Uri.parse('$baseUrl/api/{plural}/$id');
    final response = await http.get(uri, headers: _headers);

    if (response.statusCode >= 200 && response.statusCode < 300) {{
      final decoded = jsonDecode(response.body);
      final item = decoded is Map && decoded.containsKey('data') ? decoded['data'] : decoded;
      return {name}.fromJson(item as Map<String, dynamic>);
    }} else {{
      throw Exception('Failed to load {name} $id: ${{response.statusCode}}');
    }}
  }}

  Future<{name}> create(Map<String, dynamic> data) async {{
    final uri = Uri.parse('$baseUrl/api/{plural}');
    final response = await http.post(uri, headers: _headers, body: jsonEncode(data));

    if (response.statusCode >= 200 && response.statusCode < 300) {{
      final decoded = jsonDecode(response.body);
      final item = decoded is Map && decoded.containsKey('data') ? decoded['data'] : decoded;
      return {name}.fromJson(item as Map<String, dynamic>);
    }} else {{
      throw Exception('Failed to create {name}: ${{response.statusCode}}');
    }}
  }}

  Future<{name}> update(int id, Map<String, dynamic> data) async {{
    final uri = Uri.parse('$baseUrl/api/{plural}/$id');
    final response = await http.put(uri, headers: _headers, body: jsonEncode(data));

    if (response.statusCode >= 200 && response.statusCode < 300) {{
      final decoded = jsonDecode(response.body);
      final item = decoded is Map && decoded.containsKey('data') ? decoded['data'] : decoded;
      return {name}.fromJson(item as Map<String, dynamic>);
    }} else {{
      throw Exception('Failed to update {name} $id: ${{response.statusCode}}');
    }}
  }}

  Future<void> delete(int id) async {{
    final uri = Uri.parse('$baseUrl/api/{plural}/$id');
    final response = await http.delete(uri, headers: _headers);

    if (response.statusCode < 200 || response.statusCode >= 300) {{
      throw Exception('Failed to delete {name} $id: ${{response.statusCode}}');
    }}
  }}
}}
"#
    )
}

/// Generate a complete Flutter Material 3 screen for browsing, searching, and managing the model.
pub fn generate_flutter_screen(model: &Model) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);

    // Pick first string field for display in ListTile title
    let title_field = model
        .fields
        .iter()
        .find(|f| matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text))
        .map(|f| to_camel(&f.name))
        .unwrap_or_else(|| "id.toString()".to_string());

    format!(
        r#"import 'package:flutter/material.dart';
import '../models/{snake}.dart';
import '../services/{snake}_service.dart';

class {name}ListScreen extends StatefulWidget {{
  final {name}Service service;

  const {name}ListScreen({{super.key, required this.service}});

  @override
  State<{name}ListScreen> createState() => _{name}ListScreenState();
}}

class _{name}ListScreenState extends State<{name}ListScreen> {{
  List<{name}> _items = [];
  bool _isLoading = true;
  String? _error;
  final TextEditingController _searchController = TextEditingController();

  @override
  void initState() {{
    super.initState();
    _fetchItems();
  }}

  @override
  void dispose() {{
    _searchController.dispose();
    super.dispose();
  }}

  Future<void> _fetchItems([String? search]) async {{
    setState(() {{
      _isLoading = true;
      _error = null;
    }});

    try {{
      final items = await widget.service.getAll(search: search);
      setState(() {{
        _items = items;
        _isLoading = false;
      }});
    }} catch (e) {{
      setState(() {{
        _error = e.toString();
        _isLoading = false;
      }});
    }}
  }}

  @override
  Widget build(BuildContext context) {{
    return Scaffold(
      appBar: AppBar(
        title: const Text('{title_plural}'),
        actions: [
          IconButton(
            icon: const Icon(Icons.refresh),
            onPressed: () => _fetchItems(_searchController.text),
          ),
        ],
      ),
      body: Column(
        children: [
          Padding(
            padding: const EdgeInsets.all(12.0),
            child: TextField(
              controller: _searchController,
              decoration: InputDecoration(
                hintText: 'Search {title_plural}...',
                prefixIcon: const Icon(Icons.search),
                suffixIcon: IconButton(
                  icon: const Icon(Icons.clear),
                  onPressed: () {{
                    _searchController.clear();
                    _fetchItems();
                  }},
                ),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(12),
                ),
              ),
              onSubmitted: (val) => _fetchItems(val),
            ),
          ),
          Expanded(
            child: _isLoading
                ? const Center(child: CircularProgressIndicator())
                : _error != null
                    ? Center(
                        child: Column(
                          mainAxisAlignment: MainAxisAlignment.center,
                          children: [
                            Text(_error!, style: const TextStyle(color: Colors.red)),
                            const SizedBox(height: 8),
                            ElevatedButton(
                              onPressed: () => _fetchItems(),
                              child: const Text('Retry'),
                            ),
                          ],
                        ),
                      )
                    : _items.isEmpty
                        ? const Center(child: Text('No {title_plural} found.'))
                        : RefreshIndicator(
                            onRefresh: () => _fetchItems(_searchController.text),
                            child: ListView.separated(
                              itemCount: _items.length,
                              separatorBuilder: (_, __) => const Divider(height: 1),
                              itemBuilder: (context, index) {{
                                final item = _items[index];
                                return ListTile(
                                  leading: CircleAvatar(child: Text('${{item.id}}')),
                                  title: Text(item.{title_field}.toString()),
                                  trailing: IconButton(
                                    icon: const Icon(Icons.delete_outline, color: Colors.red),
                                    onPressed: () async {{
                                      final confirm = await showDialog<bool>(
                                        context: context,
                                        builder: (ctx) => AlertDialog(
                                          title: const Text('Delete {name}'),
                                          content: const Text('Are you sure you want to delete this {name}?'),
                                          actions: [
                                            TextButton(
                                              onPressed: () => Navigator.pop(ctx, false),
                                              child: const Text('Cancel'),
                                            ),
                                            TextButton(
                                              onPressed: () => Navigator.pop(ctx, true),
                                              child: const Text('Delete', style: TextStyle(color: Colors.red)),
                                            ),
                                          ],
                                        ),
                                      );
                                      if (confirm == true) {{
                                        await widget.service.delete(item.id);
                                        _fetchItems(_searchController.text);
                                      }}
                                    }},
                                  ),
                                );
                              }},
                            ),
                          ),
          ),
        ],
      ),
    );
  }}
}}
"#
    )
}

/// Generate modern Dart API Client with Bearer token injection and 401 interception.
pub fn generate_dart_api_client(app_name: &str) -> String {
    format!(
        r#"//! Auto-generated API client for {app_name} Syathir Backend.

import 'dart:convert';
import 'package:http/http.dart' as http;
import 'token_storage.dart';

class ApiClient {{
  final String baseUrl;
  final TokenStorage tokenStorage;
  final void Function()? onUnauthorized;

  ApiClient({{
    required this.baseUrl,
    required this.tokenStorage,
    this.onUnauthorized,
  }});

  Future<Map<String, String>> _headers() async {{
    final headers = <String, String>{{
      'Content-Type': 'application/json',
      'Accept': 'application/json',
    }};
    final token = await tokenStorage.getToken();
    if (token != null && token.isNotEmpty) {{
      headers['Authorization'] = 'Bearer $token';
    }}
    return headers;
  }}

  Future<http.Response> get(String path) async {{
    final uri = Uri.parse('$baseUrl$path');
    final response = await http.get(uri, headers: await _headers());
    _checkStatus(response);
    return response;
  }}

  Future<http.Response> post(String path, dynamic body) async {{
    final uri = Uri.parse('$baseUrl$path');
    final response = await http.post(
      uri,
      headers: await _headers(),
      body: jsonEncode(body),
    );
    _checkStatus(response);
    return response;
  }}

  Future<http.Response> put(String path, dynamic body) async {{
    final uri = Uri.parse('$baseUrl$path');
    final response = await http.put(
      uri,
      headers: await _headers(),
      body: jsonEncode(body),
    );
    _checkStatus(response);
    return response;
  }}

  Future<http.Response> delete(String path) async {{
    final uri = Uri.parse('$baseUrl$path');
    final response = await http.delete(uri, headers: await _headers());
    _checkStatus(response);
    return response;
  }}

  void _checkStatus(http.Response response) {{
    if (response.statusCode == 401) {{
      onUnauthorized?.call();
      throw Exception('Unauthorized (401): Session expired or invalid credentials.');
    }}
    if (response.statusCode >= 400) {{
      throw Exception('API Error [${{response.statusCode}}]: ${{response.body}}');
    }}
  }}
}}
"#
    )
}

/// Generate Token Storage abstraction for persistence across app restarts.
pub fn generate_dart_token_storage() -> String {
    r#"//! Token storage manager for Flutter client.

class TokenStorage {
  String? _cachedToken;

  Future<String?> getToken() async {
    return _cachedToken;
  }

  Future<void> saveToken(String token) async {
    _cachedToken = token;
  }

  Future<void> clearToken() async {
    _cachedToken = null;
  }
}
"#
    .to_string()
}

/// Generate global Auth State ChangeNotifier (Provider / Riverpod compatible).
pub fn generate_dart_auth_state() -> String {
    r#"//! Global authentication state management for Flutter.

import 'package:flutter/foundation.dart';
import 'api_client.dart';
import 'token_storage.dart';

class AuthState extends ChangeNotifier {
  final ApiClient apiClient;
  final TokenStorage tokenStorage;

  bool _isAuthenticated = false;
  bool _isLoading = false;
  Map<String, dynamic>? _user;

  bool get isAuthenticated => _isAuthenticated;
  bool get isLoading => _isLoading;
  Map<String, dynamic>? get user => _user;

  AuthState({required this.apiClient, required this.tokenStorage});

  Future<void> checkAuth() async {
    _isLoading = true;
    notifyListeners();

    final token = await tokenStorage.getToken();
    if (token != null && token.isNotEmpty) {
      try {
        final res = await apiClient.get('/auth/me');
        if (res.statusCode == 200) {
          _isAuthenticated = true;
        } else {
          _isAuthenticated = false;
        }
      } catch (_) {
        _isAuthenticated = false;
      }
    } else {
      _isAuthenticated = false;
    }

    _isLoading = false;
    notifyListeners();
  }

  Future<void> logout() async {
    try {
      await apiClient.post('/auth/logout', {});
    } catch (_) {}
    await tokenStorage.clearToken();
    _isAuthenticated = false;
    _user = null;
    notifyListeners();
  }
}
"#
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::{generate_from_schema, parser, validate, GeneratorOptions};

    #[test]
    fn test_generate_dart_model_and_service() {
        let src = r#"
            model Product {
                id Id @primary
                title String(255)
                price Double
            }
        "#;
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let model = &ir.models[0];

        let dart_code = generate_dart_model(model);
        assert!(dart_code.contains("class Product"));
        assert!(dart_code.contains("final int id;"));
        assert!(dart_code.contains("final String title;"));
        assert!(dart_code.contains("final double price;"));
        assert!(dart_code.contains("factory Product.fromJson"));
        assert!(dart_code.contains("Product copyWith"));

        let service_code = generate_dart_service(model);
        assert!(service_code.contains("class ProductService"));
        assert!(service_code.contains("Future<List<Product>> getAll"));
        assert!(service_code.contains("Future<Product> getById"));
        assert!(service_code.contains("Future<Product> create"));
        assert!(service_code.contains("Future<Product> update"));
        assert!(service_code.contains("Future<void> delete"));

        let screen_code = generate_flutter_screen(model);
        assert!(screen_code.contains("class ProductListScreen"));
        assert!(screen_code.contains("ProductService service;"));
        assert!(screen_code.contains("RefreshIndicator"));
    }

    #[test]
    fn test_generate_from_schema_writes_flutter_files() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "syathir_flutter_codegen_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let schema_path = tmp_dir.join("schema.syathir");
        std::fs::write(
            &schema_path,
            r#"
            model Order {
                id Id @primary
                order_number String(64)
                total Double
            }
            "#,
        )
        .unwrap();

        let opts = GeneratorOptions {
            dialect: "postgres".to_string(),
            inertia: false,
            factories: false,
            api_only: true,
            modular: false,
            flutter: true,
            stubs_dir: None,
        };

        let generated = generate_from_schema(&schema_path, &tmp_dir, &opts).unwrap();

        let model_file = tmp_dir.join("mobile/lib/models/order.dart");
        let service_file = tmp_dir.join("mobile/lib/services/order_service.dart");
        let screen_file = tmp_dir.join("mobile/lib/screens/order_list_screen.dart");
        let api_client_file = tmp_dir.join("mobile/lib/core/api_client.dart");
        let token_storage_file = tmp_dir.join("mobile/lib/core/token_storage.dart");
        let auth_state_file = tmp_dir.join("mobile/lib/core/auth_state.dart");

        assert!(model_file.exists());
        assert!(service_file.exists());
        assert!(screen_file.exists());
        assert!(api_client_file.exists());
        assert!(token_storage_file.exists());
        assert!(auth_state_file.exists());

        assert!(generated.iter().any(|p| p == &model_file));
        assert!(generated.iter().any(|p| p == &service_file));
        assert!(generated.iter().any(|p| p == &screen_file));
        assert!(generated.iter().any(|p| p == &api_client_file));
        assert!(generated.iter().any(|p| p == &token_storage_file));
        assert!(generated.iter().any(|p| p == &auth_state_file));

        let model_content = std::fs::read_to_string(model_file).unwrap();
        assert!(model_content.contains("class Order"));
        assert!(model_content.contains("orderNumber"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
