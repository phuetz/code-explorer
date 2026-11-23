function leaf() {}
abstract class Base {
  run() { this.work(); }
  work() { leaf(); }
}
export function main(b: Base) { b.run(); }
