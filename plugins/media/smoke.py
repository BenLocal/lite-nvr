"""Run a trusted example with wasmtime 51.0.0. This is not the production host."""

import sys

from wasmtime import Engine, Store
from wasmtime.component import Component, Linker, Record, Variant


def main(path):
    engine = Engine()
    store = Store(engine)
    component = Component.from_file(engine, path)
    instance = Linker(engine).instantiate(store, component)
    interface = instance.get_export_index(store, "litenvr:plugin/processor@0.1.0")
    assert interface is not None

    def call(name, *args):
        index = instance.get_export_index(store, name, interface)
        assert index is not None
        func = instance.get_func(store, index)
        assert func is not None
        result = func(store, *args)
        func.post_return(store)
        return result

    assert call("configure", "{}") is None
    sample = Record()
    sample.discontinuity = False
    for seq, level in enumerate([0.0, 0.5, 1.0]):
        sample.sequence = seq
        setattr(sample, "time-ms", seq * 20)
        sample.data = Variant("audio", [level, -level] * 160)
        event, = call("process", sample).events
        assert event.name == "audio.rms" and float(event.value) == level
        print(event.name, event.value)
    assert not call("flush").events


if __name__ == "__main__":
    main(sys.argv[1])
