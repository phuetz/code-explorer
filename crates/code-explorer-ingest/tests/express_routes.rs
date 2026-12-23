//! Each anonymous Express handler is its own caller, named by method and path.

use code_explorer_core::graph::RelationshipType;
use code_explorer_ingest::pipeline::{run_pipeline, PipelineOptions};

const SOURCE: &str = r#"
import { Router, Request } from 'express';
const router = Router();
const cache: any = {};

function allowed(req: Request) { return true; }

router.use((req, res, next) => { allowed(req); next(); });

router.get('/', asyncHandler(async (req: Request) => {
  [1].filter((n) => allowed(req));
  new Audit();
}));

router.get('/:id', requireScope('read'), async (req: Request) => {
  function nested() { allowed(req); }
  allowed(req);
});

router.get('/latest', (req: Request) => {
  const kept = [1].filter((n) => allowed(req));
});

router.post('/:id', (req: Request) => { allowed(req); });
router.post('/:id', (req: Request) => { allowed(req); });

export function register(app: any) {
  app.delete('/items', (req: Request) => allowed(req));
}

cache.get('/key', () => allowed(cache));

class Audit {}
"#;

async fn index() -> (Vec<(String, String)>, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("routes.ts"), SOURCE).unwrap();
    let options = PipelineOptions {
        skip_git: true,
        ..Default::default()
    };
    let graph = run_pipeline(root.path(), None, options)
        .await
        .unwrap()
        .graph;
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|rel| rel.rel_type == RelationshipType::Calls)
        .map(|rel| {
            let source = graph.get_node(&rel.source_id).expect("known caller");
            let target = graph.get_node(&rel.target_id).expect("known callee");
            (
                target.properties.name.clone(),
                source.properties.name.clone(),
            )
        })
        .collect();
    calls.sort();
    let mut ids: Vec<_> = calls
        .iter()
        .filter_map(|(_, caller)| {
            graph
                .iter_nodes()
                .find(|node| node.properties.name == *caller)
                .map(|node| node.id.clone())
        })
        .collect();
    ids.sort();
    ids.dedup();
    (calls, ids)
}

#[tokio::test]
async fn anonymous_handlers_are_distinct_callers() {
    let (calls, ids) = index().await;
    let callers: Vec<&str> = calls
        .iter()
        .filter(|(callee, _)| callee == "allowed")
        .map(|(_, caller)| caller.as_str())
        .collect();
    assert_eq!(
        callers,
        [
            "DELETE /items",
            "GET /",
            "GET /latest",
            "GET /{id}",
            "POST /{id}",
            "POST /{id} #2",
            "nested",
            // A global middleware and a `.get` on something else keep the file.
            "routes.ts",
        ]
    );
    assert!(calls.contains(&("Audit".to_string(), "GET /".to_string())));
    assert!(ids.contains(&"Function:routes.ts:GET /{id}".to_string()));
    assert_eq!(index().await.1, ids, "identifiers change between runs");
}

#[tokio::test]
async fn handlers_keep_the_types_and_the_caller_of_their_factory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("factory.ts"),
        r#"
import { Router } from 'express';
export class Client { ping() {} }
export class Other { ping() {} }

export function createRoutes() {
  const router = Router();
  const client = new Other();
  router.get('/ping', () => client.ping());
  return router;
}
"#,
    )
    .unwrap();
    let options = PipelineOptions {
        skip_git: true,
        ..Default::default()
    };
    let graph = run_pipeline(root.path(), None, options)
        .await
        .unwrap()
        .graph;
    let calls: Vec<_> = graph
        .iter_relationships()
        .filter(|rel| rel.rel_type == RelationshipType::Calls)
        .map(|rel| (rel.source_id.as_str(), rel.target_id.as_str()))
        .collect();
    let route = "Function:factory.ts:GET /ping";
    assert!(
        calls.contains(&(route, "Method:factory.ts:Other.ping")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("Function:factory.ts:createRoutes", route)),
        "{calls:?}"
    );
}
