using ReviewImported;
namespace ReviewImported { public class Helper { public static string Token() { return "imported"; } } }
namespace ReviewConsumer { public class ImportController { public string RunImport() { return Helper.Token(); } } }
