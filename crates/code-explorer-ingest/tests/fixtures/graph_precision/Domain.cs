using System.Threading.Tasks;
namespace Shop.Api;
public class Message { public string CorrelationId() => "id"; }
public class Request : Message { }
public class Item { public void UpdateType(int id) { } }
public interface IStore<T> { Task<T> GetByIdAsync(int id); }
public interface IService { void Add(); }
public class Service : IService { public void Add() { } }
public class Endpoint {
    private IStore<Item> _store;
    private IService _service;
    public async Task Handle(Request request) {
        request.CorrelationId();
        var item = await _store.GetByIdAsync(1);
        item.UpdateType(2);
        _service.Add();
    }
    public void ConcreteTest() {
        var service = new Service();
        service.Add();
    }
}
