"""The library uses ctypes and is independent of the CPython ABI."""

from pathlib import Path

from setuptools import Distribution, setup
from setuptools.command.bdist_wheel import bdist_wheel


class NativeDistribution(Distribution):
    # Install the ctypes library into platlib, even without a Python extension.
    def has_ext_modules(self):
        return True


class NativeWheel(bdist_wheel):
    def finalize_options(self):
        super().finalize_options()
        if not list(Path("corint_codel").glob("libcodel_ffi.*")):
            raise RuntimeError("Build with scripts/package-bindings.sh to include the native library")
        self.root_is_pure = False

    def get_tag(self):
        return "py3", "none", self.plat_name.replace("-", "_").replace(".", "_")


setup(distclass=NativeDistribution, cmdclass={"bdist_wheel": NativeWheel})
