using System.Web.Mvc;
namespace Example {
    public class CasesController : Controller {
        private readonly ICaseService _cases;
        public ICaseService Cases { get; set; }
        private readonly IStore<string> _store;
        public CasesController(ICaseService service, IStore<string> store) { _cases = service; _store = store; }
        public ActionResult Edit(int id) { _cases.ModifyCase(id); return View(); }
        public void ViaConditional(int id) { _cases?.ModifyCase(id); }
        public void ViaProperty(int id) { Cases.ModifyCase(id); }
        public void ViaParameter(ICaseService service, int id) { service.ModifyCase(id); }
        public void ViaLocal(int id) { ICaseService local = _cases; local.ModifyCase(id); }
        public string Read(int id) { return _store.Find(id); }
    }
}
