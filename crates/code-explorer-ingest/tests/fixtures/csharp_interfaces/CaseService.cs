namespace Example {
    public class CaseService : ICaseService {
        public void ModifyCase(int id) { this.ValidateCase(id); SaveCase(id); }
        private void ValidateCase(int id) { }
        private void SaveCase(int id) { }
    }
    public class CaseStore : IStore<string> { public string Find(int id) { return "case"; } }
}
