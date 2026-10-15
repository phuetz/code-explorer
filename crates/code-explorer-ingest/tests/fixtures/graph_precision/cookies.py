class Jar:
    def update(self, other):
        self.set_cookie(other)
    def set_cookie(self, other):
        pass
    def copy(self):
        jar = Jar()
        jar.update(self)
        return jar

def ordinary_updates():
    data = {}
    data.update({})
    headers.update({})
    environment.update({})

class BuiltinHomonym:
    def set(self, value):
        pass

def builtin_sets():
    return set([])
