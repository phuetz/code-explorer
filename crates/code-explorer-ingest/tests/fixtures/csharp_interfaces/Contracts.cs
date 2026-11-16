namespace Example {
    public interface ICaseService { void ModifyCase(int id); }
    public interface IStore<T> { T Find(int id); }
}
