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

def band_admin_without_form():
    class BandAdmin:
        pass
    BandAdmin().get_form()

def band_admin_with_form():
    class BandAdmin:
        def get_form(self):
            pass

class AliasOwner:
    def __init__(self):
        self.factory = None

    def call_factory(self):
        factory = self.factory or other.factory
        factory()

    def reassigned_factory(self):
        factory = self.factory
        factory = other
        factory()

    def parameter_factory(self, factory):
        factory()
