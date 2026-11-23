function leaf() {}
function cheap() {}
abstract class Base {
  run() { const f = () => { this.work(); }; f(); }
  work() { leaf(); }
}
class Other { work() { cheap(); } }
export function main(b: Base) { b.run(); }
