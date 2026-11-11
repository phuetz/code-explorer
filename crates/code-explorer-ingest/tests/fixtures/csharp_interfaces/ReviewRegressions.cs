namespace ReviewCases {
    public interface IClientManager<T> : IClientManager { T GetTyped(); }
    public interface IClientManager {
        string GetAllClients();
        string GetAllByUserId(long id);
    }
    public class ClientManager : IClientManager {
        public string GetAllClients() { return "clients"; }
        public string GetAllByUserId(long id) { return "client"; }
    }
    public class ClientManager<T> : IClientManager<T> {
        public T GetTyped() { return default(T); }
        public string GetAllClients() { return "typed clients"; }
        public string GetAllByUserId(long id) { return "typed client"; }
    }
    public class ClientController {
        private readonly IClientManager _clients;
        private readonly IClientManager<string> _typed;
        public ClientController(IClientManager clients, IClientManager<string> typed) { _clients = clients; _typed = typed; }
        public string Invoke() { return _clients.GetAllClients(); }
        public string Notify(long id) { return _clients.GetAllByUserId(id); }
        public string Typed() { return _typed.GetTyped(); }
        public string Inherited() { return _typed.GetAllClients(); }
    }
    public interface IPriceService {
        void Price(int id);
        void Price(string name);
    }
    public class PriceService : IPriceService {
        public void Price(int id) { }
        public void Price(string name) { }
    }
    public class PriceController {
        private int _id;
        public void Shadow(IPriceService service, string _id) { service.Price(this._id); }
        public void Number(IPriceService service) { service.Price(1); }
        public void Text(IPriceService service, string name) { service.Price(name); }
        public void Uncertain(IPriceService service, dynamic value) { service.Price(value); }
    }
    public interface IFormatter { string Format<T>(T value); string Format(string value); }
    public class Formatter : IFormatter {
        public string Format<U>(U value) { return "generic"; }
        public string Format(string value) { return value; }
    }
    public class FormatController {
        public string Explicit(IFormatter service) { return service.Format<int>(1); }
        public string Concrete(IFormatter service) { return service.Format("text"); }
    }

}
