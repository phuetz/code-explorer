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

/// `caller -> callee` names of the calls between functions of one file.
async fn calls_of(source: &str) -> Vec<String> {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("routes.ts"), source).unwrap();
    let options = PipelineOptions {
        skip_git: true,
        ..Default::default()
    };
    let graph = run_pipeline(root.path(), None, options)
        .await
        .unwrap()
        .graph;
    let short = |id: &str| id.rsplit("routes.ts:").next().unwrap().to_string();
    let mut calls: Vec<_> = graph
        .iter_relationships()
        .filter(|rel| rel.rel_type == RelationshipType::Calls)
        .map(|rel| format!("{} -> {}", short(&rel.source_id), short(&rel.target_id)))
        .collect();
    calls.sort();
    calls
}

#[tokio::test]
async fn a_middleware_never_takes_the_name_of_the_handler() {
    let calls = calls_of(
        "import { Router } from 'express';\nconst router = Router();\n\
         function check(r: any) {}\nfunction handle(r: any) {}\n\
         router.post('/x', requireAuth((req) => check(req)), (req, res) => handle(req));\n\
         router.get('/y', (req, res, next) => { check(req); next(); }, (req, res) => handle(req));\n\
         router.put('/z', requireAuth((req) => check(req)), handle);\n",
    )
    .await;
    assert_eq!(
        calls,
        [
            // A function given to a middleware factory belongs to the file.
            "File:routes.ts -> check",
            "GET /y #2 -> check",
            "GET /y -> handle",
            "POST /x -> handle",
        ]
    );
}

#[tokio::test]
async fn each_handler_keeps_the_types_of_its_own_variables() {
    let calls = calls_of(
        "import { Router } from 'express';\n\
         export class A { run() {} }\nexport class B { run() {} }\n\
         export class C { run() {} }\n\
         const router = Router();\nconst shared = new C();\n\
         router.get('/a', (req, res) => { const svc = new A(); svc.run(); });\n\
         router.get('/b', (req, res) => { const svc = new B(); const go = () => svc.run(); go(); });\n\
         router.get('/c', (req, res) => { shared.run(); });\n",
    )
    .await;
    let runs: Vec<_> = calls.iter().filter(|c| c.ends_with(".run")).collect();
    assert_eq!(
        runs,
        ["GET /a -> A.run", "GET /c -> C.run", "go -> B.run"],
        "{calls:?}"
    );
}

#[tokio::test]
async fn chained_routes_and_member_wrappers_are_handlers_too() {
    let calls = calls_of(
        "import { Router } from 'express';\nconst router = Router();\n\
         function one() {}\nfunction two() {}\nfunction three() {}\n\
         router.get('/a', () => one()).post('/b', () => two());\n\
         router.put('/c', utils.asyncHandler(async () => three()));\n",
    )
    .await;
    assert_eq!(
        calls,
        ["GET /a -> one", "POST /b -> two", "PUT /c -> three"]
    );
}

#[tokio::test]
async fn the_response_of_a_global_middleware_is_not_an_object_of_the_file() {
    let calls = calls_of(
        "import express from 'express';\nconst requests = { redirect: [] as string[] };\n\
         const app = express();\napp.post('/a', (req, res) => { res.end(); });\n\
         app.use((req, res) => { res.redirect(302, '/b'); });\n",
    )
    .await;
    assert!(
        !calls.iter().any(|call| call.contains("-> redirect")),
        "{calls:?}"
    );
}
