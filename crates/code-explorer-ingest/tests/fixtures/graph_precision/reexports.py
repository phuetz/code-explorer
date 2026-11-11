import pyexports
import pyexports as api
import pyexports.helpers
import pyother as other
import pyexports.cycle_a as cycle
from pyexports import url_for as build_url

def via_package():
    return pyexports.url_for()

def via_alias():
    return api.url_for()

def via_dotted_module():
    return pyexports.helpers.url_for()

def via_named():
    return build_url()

def via_other():
    return other.url_for()

def shadow_parameter(api):
    return api.url_for()

def shadow_assignment():
    api = unknown()
    return api.url_for()

def no_global_fallback():
    return api.missing()

def cyclic_missing():
    return cycle.missing()
