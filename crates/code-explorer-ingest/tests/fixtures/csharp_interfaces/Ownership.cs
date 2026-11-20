namespace Example {
    public interface ILeft { void Execute(int id); }
    public interface IRight { void Execute(int id); }
    public class LeftWorker : ILeft { public void Execute(int id) { } }
    public class RightWorker : IRight { public void Execute(int id) { } }
    public class OwnershipProbe {
        private readonly IRight _worker;
        public OwnershipProbe(IRight injected) { _worker = injected; }
        public void Dispatch() { _worker.Execute(1); }
        public void Shadow(ILeft _worker) { _worker.Execute(1); this._worker.Execute(2); }
    }
    public interface IPayload<T> { void Put(T item); }
    public class PayloadStore : IPayload<string> { public void Put(string item) { } }
    public class PayloadProbe {
        public void Write(IPayload<string> store) { store.Put("item"); }
    }
    public interface IOptional { void Accept(int id = 1); }
    public class OptionalWorker : IOptional { public void Accept(int id = 1) { } }
    public class OptionalProbe { public void InvokeOptional(IOptional worker) { worker.Accept(); } }
    public interface IExplicit { void Execute(int id); }
    public class ExplicitWorker : IExplicit { void IExplicit.Execute(int id) { } }
    public class WrongNamespaceProbe { public void NoGuess(External.IRight worker) { worker.Execute(1); } }
    public interface IOverloaded { void Run(int id); void Run(string id); }
    public class OverloadProbe { public void Invoke(IOverloaded target) { target.Run(1); } }
}
