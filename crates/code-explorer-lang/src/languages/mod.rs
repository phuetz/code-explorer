pub mod c;
pub mod cpp;
pub mod csharp;
pub mod go;
pub mod java;
pub mod javascript;
pub mod kotlin;
pub mod php;
pub mod python;
pub mod rattle;
pub mod razor;
pub mod ruby;
pub mod rust_lang;
pub mod swift;
pub mod typescript;

pub use c::CProvider;
pub use cpp::CppProvider;
pub use csharp::CSharpProvider;
pub use go::GoProvider;
pub use java::JavaProvider;
pub use javascript::JavaScriptProvider;
pub use kotlin::KotlinProvider;
pub use php::PhpProvider;
pub use python::PythonProvider;
pub use rattle::RattleProvider;
pub use razor::RazorProvider;
pub use ruby::RubyProvider;
pub use rust_lang::RustProvider;
pub use swift::SwiftProvider;
pub use typescript::TypeScriptProvider;

pub mod cobol;
pub use cobol::CobolProvider;

pub mod legacy;
pub(crate) mod optional;
