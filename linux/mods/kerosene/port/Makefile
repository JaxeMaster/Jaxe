# Kerosene as a native mod for jaxe on Linux (x86-64): jaxe/out/kerosene/, a folder for jaxe's mods folder.
#
# build.sh puts this folder into Kerosene's source as jaxe/ and runs it there.
#
# Needs g++ with C++17 (13 is what it was built with) and jaxe_mod.h from jaxe's source.
JAXE_SDK ?= $(error set JAXE_SDK to the folder with jaxe_mod.h: linux/crates/jaxe-mod/include in the source of jaxe)
CXX      ?= g++
ROOT     := ..
OBJ      := out/obj
MOD      := out/kerosene
SRC      := $(wildcard $(ROOT)/src/*.cpp $(ROOT)/src/*/*.cpp *.cpp)
OBJS     := $(patsubst %.cpp,$(OBJ)/%.o,$(subst $(ROOT)/,,$(SRC)))
VERSION  := $(shell sed -n 's/^\#define KEROSENE_VERSION_STRING "\(.*\)".*/\1/p' $(ROOT)/src/version.h)
# -fno-strict-aliasing, -fwrapv: the source is written for MSVC, which assumes neither rule.
FLAGS    := -std=c++17 -O2 -fPIC -fvisibility=hidden -fno-strict-aliasing -fwrapv -fno-delete-null-pointer-checks \
            -U_FORTIFY_SOURCE -w -DKEROSENE_JAXE -I. -Icompat -I$(ROOT)/sdk/vicehook/inc -I$(ROOT)/src -I$(ROOT)/include

all: $(MOD)/libkerosene.so $(MOD)/mod.toml

$(MOD)/libkerosene.so: $(OBJS)
	@mkdir -p $(@D)
	$(CXX) -shared -o $@ $^ -static-libstdc++ -static-libgcc -pthread -Wl,--no-undefined -Wl,-z,nodelete \
	    -Wl,-z,noexecstack -Wl,--exclude-libs,ALL -s

$(MOD)/mod.toml: mod.toml.in $(ROOT)/src/version.h
	@mkdir -p $(@D)
	sed 's/@VERSION@/$(VERSION)/' $< > $@

$(OBJ)/src/%.o: $(ROOT)/src/%.cpp
	@mkdir -p $(@D)
	$(CXX) $(FLAGS) -I$(JAXE_SDK) -MMD -MP -c $< -o $@

$(OBJ)/%.o: %.cpp
	@mkdir -p $(@D)
	$(CXX) $(FLAGS) -I$(JAXE_SDK) -MMD -MP -c $< -o $@

out/mock_host: test/mock_host.cpp test/run_guarded.h
	$(CXX) -std=c++17 -O1 -g -Wall -I$(JAXE_SDK) $< -o $@ -ldl -pthread

out/guard_test: test/guard_test.cpp guard.cpp test/run_guarded.h
	$(CXX) $(FLAGS) -I$(JAXE_SDK) test/guard_test.cpp guard.cpp -o $@ -pthread

out/vehicles_test: test/vehicles_test.cpp vehicles.cpp guard.cpp host.h test/run_guarded.h
	$(CXX) $(FLAGS) -I$(JAXE_SDK) test/vehicles_test.cpp vehicles.cpp guard.cpp -o $@ -pthread

out/undo_test: test/vehicles_test.cpp $(OBJS)
	$(CXX) $(FLAGS) -DKJ_ALL -I$(JAXE_SDK) test/vehicles_test.cpp $(OBJS) -o $@ -pthread -ldl

out/services_test: test/services_test.cpp services.cpp fonts.cpp fonts.h
	$(CXX) $(FLAGS) -I$(JAXE_SDK) test/services_test.cpp services.cpp fonts.cpp -o $@ -pthread

# VISE: an unpacked VISE Linux bundle, for `make vise-test`.
out/vise_test: test/vise_test.cpp vise.cpp guard.cpp host.h test/run_guarded.h
	$(CXX) $(FLAGS) -I$(JAXE_SDK) test/vise_test.cpp vise.cpp guard.cpp -o $@ -pthread -ldl
vise-test: out/vise_test
	LD_PRELOAD=$(VISE)/libvise_core.so VISE_ROOT_DIR=$(VISE) VISE_LINUX_SKIP_TLS_CHECK=1 ./out/vise_test
	LD_PRELOAD=$(VISE)/libvise_core.so VISE_ROOT_DIR=$(VISE) VISE_LINUX_SKIP_TLS_CHECK=1 ./out/vise_test late
	LD_PRELOAD=$(VISE)/libvise_core.so VISE_ROOT_DIR=$(VISE) VISE_LINUX_SKIP_TLS_CHECK=1 ./out/vise_test far

# FONT: any TrueType file, for the test of a theme's fonts.
FONT ?= $(firstword $(shell fc-list -f '%{file}\n' 2>/dev/null | grep -i '\.ttf$$'))
out/spawn_test: test/spawn_test.cpp $(OBJS)
	$(CXX) $(FLAGS) -I$(JAXE_SDK) test/spawn_test.cpp $(OBJS) -o $@ -pthread -ldl
check: all out/mock_host out/guard_test out/services_test out/spawn_test out/vehicles_test out/undo_test
	./out/spawn_test
	./out/guard_test
	./out/vehicles_test
	./out/undo_test
	./out/services_test $(FONT)
	./out/mock_host $(MOD)

# A mod for jaxe's own runtime (see the file): the features that change the game's code, against made-up game code.
hook-test: out/hook_test/kerosene/libkerosene.so
out/hook_test/kerosene/libkerosene.so: test/hook_test.cpp $(OBJS) $(MOD)/mod.toml
	@mkdir -p $(@D)
	$(CXX) $(FLAGS) -I$(JAXE_SDK) -shared -o $@ $< -DDllMain=kerosene_main $(ROOT)/src/main.cpp $(filter-out %/main.o %/bodyshape.o %/firstperson.o %/restricted.o %/training_data.o,$(OBJS)) \
	    -static-libstdc++ -static-libgcc -pthread -Wl,--no-undefined -Wl,-z,nodelete -Wl,--exclude-libs,ALL
	cp $(MOD)/mod.toml $(@D)/

clean:
	rm -rf out

.PHONY: all check hook-test vise-test clean
-include $(OBJS:.o=.d)
