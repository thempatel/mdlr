use mdlr_metrics::{FileTokens, compute_duplication};
use std::collections::HashMap;
use std::fs;

const MIN_TOKENS: usize = 50;

/// `duplication_pct` per unit id for a project made of `files`.
fn duplication(files: &[(&str, &str)]) -> HashMap<String, usize> {
    let dir = tempfile::tempdir().unwrap();
    for (path, src) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, src).unwrap();
    }
    let paths = mdlr_extract::project_files(dir.path());
    let extracted = mdlr_extract::extract(dir.path(), &paths);
    let tokens: Vec<FileTokens> = extracted
        .iter()
        .map(|f| FileTokens { path: &f.path, tokens: &f.tokens })
        .collect();
    let units: Vec<_> =
        extracted.iter().flat_map(|f| f.units.clone()).collect();
    compute_duplication(&tokens, &units, MIN_TOKENS)
        .distribution
        .into_iter()
        .collect()
}

const TOTALS: &str = "
export function totals(orders: Order[]): Summary {
  let count = 0;
  let sum = 0;
  for (const order of orders) {
    if (order.status === 'paid') {
      count += 1;
      sum += order.amount * (1 - order.discount);
    }
  }
  return { count, sum, average: count > 0 ? sum / count : 0 };
}
";

#[test]
fn copied_functions_are_fully_duplicated() {
    let renamed = TOTALS
        .replace("totals", "revenue")
        .replace("order", "item")
        .replace("'paid'", "'shipped'");
    let dup = duplication(&[("a.ts", TOTALS), ("b.ts", &renamed)]);
    assert_eq!(dup.get("a.ts::totals"), Some(&100));
    assert_eq!(dup.get("b.ts::revenue"), Some(&100));
}

#[test]
fn comments_and_blank_lines_do_not_break_a_copy() {
    let commented = TOTALS
        .replace("let sum = 0;", "let sum = 0; /* in cents */\n")
        .replace("count += 1;", "// one more\n      count += 1;");
    let dup = duplication(&[("a.ts", TOTALS), ("b.ts", &commented)]);
    assert_eq!(dup.get("b.ts::totals"), Some(&100));
}

#[test]
fn distinct_functions_are_not_duplicated() {
    let other = "
export function label(user: User): string {
  return user.name.length > 20 ? `${user.name.slice(0, 20)}...` : user.name;
}
";
    assert!(duplication(&[("a.ts", TOTALS), ("b.ts", other)]).is_empty());
}

fn service(name: &str, model: &str) -> String {
    format!(
        "
export class {name} extends BaseService<{model}> {{
  constructor({{ orgId }}: {{ orgId: string }}) {{
    super({{ orgId, model: {model} }});
  }}

  async findOne(id: string): Promise<{model} | null> {{
    return this.repository.findOne({{ where: {{ id, orgId: this.orgId }} }});
  }}
}}
"
    )
}

/// Services whose constructors only call `super()` repeat the same tokens
/// from class to class, but there is nothing in those constructors to share.
/// The copied methods next to them still count.
#[test]
fn constructors_that_only_call_super_are_not_duplicated() {
    let files: Vec<(String, String)> =
        ["Agency", "Variation", "Offer", "Test"]
            .iter()
            .map(|m| {
                (format!("{m}.service.ts"), service(&format!("{m}Service"), m))
            })
            .collect();
    let files: Vec<(&str, &str)> =
        files.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
    let dup = duplication(&files);
    assert!(
        dup.keys().all(|id| !id.ends_with("::constructor")),
        "constructors flagged: {dup:?}"
    );
    assert_eq!(dup.get("Offer.service.ts::OfferService::findOne"), Some(&100));
}

#[test]
fn copied_constructors_with_logic_are_duplicated() {
    let class = |name: &str| {
        format!(
            "
export class {name} {{
  constructor(orders: Order[]) {{
    let count = 0;
    let sum = 0;
    for (const order of orders) {{
      if (order.status === 'paid') {{
        count += 1;
        sum += order.amount * (1 - order.discount);
      }}
    }}
    this.summary = {{ count, sum, average: count > 0 ? sum / count : 0 }};
  }}
}}
"
        )
    };
    let dup = duplication(&[("a.ts", &class("A")), ("b.ts", &class("B"))]);
    assert_eq!(dup.get("a.ts::A::constructor"), Some(&100));
}

#[test]
fn python_init_that_only_calls_super_is_not_duplicated() {
    let service = |name: &str| {
        format!(
            "
class {name}(BaseService):
    def __init__(self, org_id):
        \"\"\"Bind the service to one org.\"\"\"
        super().__init__(org_id=org_id, model={name}Model)

    def find_one(self, item_id):
        return self.repository.find_one(where={{'id': item_id, 'org_id': self.org_id}})
"
        )
    };
    let files: Vec<(String, String)> = ["agency", "offer", "variation"]
        .iter()
        .map(|m| {
            (
                format!("{m}.py"),
                service(&format!("{}Service", m.to_uppercase())),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> =
        files.iter().map(|(p, s)| (p.as_str(), s.as_str())).collect();
    let dup = duplication(&files);
    assert!(
        dup.keys().all(|id| !id.ends_with(".__init__")),
        "constructors flagged: {dup:?}"
    );
    assert_eq!(dup.get("offer::OFFERService.find_one"), Some(&100), "{dup:?}");
}

#[test]
fn percentages_stay_within_one_hundred_with_overloads() {
    let overloaded = format!(
        "
export function totals(orders: Order[]): Summary;
export function totals(orders: Order[], currency: string): Summary;
{}",
        TOTALS.trim_start().replace(
            "totals(orders: Order[]): Summary {",
            "totals(orders: Order[], currency?: string): Summary {",
        )
    );
    let dup = duplication(&[("a.ts", TOTALS), ("b.ts", &overloaded)]);
    assert!(dup.values().all(|&pct| pct <= 100), "{dup:?}");
    assert!(dup.contains_key("b.ts::totals"));
}

#[test]
fn a_copy_within_one_file_counts() {
    let twice = format!("{TOTALS}\n{}", TOTALS.replace("totals", "again"));
    let dup = duplication(&[("a.ts", &twice)]);
    assert_eq!(dup.get("a.ts::totals"), Some(&100));
    assert_eq!(dup.get("a.ts::again"), Some(&100));
}

#[test]
fn code_between_ignore_markers_is_not_duplicated() {
    let ignored =
        format!("// mdlr:ignore-start\n{TOTALS}// mdlr:ignore-end\n");
    let dup = duplication(&[("a.ts", TOTALS), ("b.ts", &ignored)]);
    assert!(dup.is_empty(), "{dup:?}");
}

#[test]
fn rust_paths_and_primitive_types_match_other_names() {
    let sum = "
pub fn sum(values: &[u32], scale: u32) -> u32 {
    let mut total = 0;
    for value in values {
        if *value > scale {
            total += self::clamp(*value, scale) * 2;
        } else {
            total += crate::widen(*value) + 1;
        }
    }
    total
}
";
    let renamed = sum
        .replace("sum(", "weigh(")
        .replace("u32", "Weight")
        .replace("self::", "util::")
        .replace("crate::", "util::");
    let dup = duplication(&[
        ("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.1.0\"\n"),
        ("src/lib.rs", "mod a;\nmod b;\n"),
        ("src/a.rs", sum),
        ("src/b.rs", &renamed),
    ]);
    assert_eq!(dup.get("x::a::sum"), Some(&100));
    assert_eq!(dup.get("x::b::weigh"), Some(&100));
}
