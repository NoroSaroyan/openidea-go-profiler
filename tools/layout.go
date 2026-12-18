// Run with go run layout.go ./package. Only standard library dependencies.
package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"go/ast"
	"go/importer"
	"go/parser"
	"go/token"
	"go/types"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
)

type packageInfo struct {
	ImportPath, Export, Dir string
	DepOnly                 bool
	GoFiles, CgoFiles       []string
	ImportMap               map[string]string
}

type layout struct {
	Name, File              string
	Line                    int
	Size, Proposed, Padding int64
	Fields, Order           []string
}

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "expected one package")
		os.Exit(2)
	}
	if err := inspect(os.Args[1]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func inspect(target string) error {
	cmd := exec.Command("go", "list", "-deps", "-export", "-json=ImportPath,Export,Dir,DepOnly,GoFiles,CgoFiles,ImportMap", target)
	cmd.Stderr = os.Stderr
	out, err := cmd.Output()
	if err != nil {
		return fmt.Errorf("list package exports: %w", err)
	}
	decoder := json.NewDecoder(bytes.NewReader(out))
	exports := make(map[string]string)
	var pkg packageInfo
	for {
		var item packageInfo
		if err := decoder.Decode(&item); errors.Is(err, io.EOF) {
			break
		} else if err != nil {
			return fmt.Errorf("decode package: %w", err)
		}
		exports[item.ImportPath] = item.Export
		if !item.DepOnly {
			pkg = item
		}
	}
	if len(pkg.CgoFiles) != 0 || len(pkg.GoFiles) == 0 {
		return errors.New("choose a package with non-test Go files and no cgo files")
	}
	fset := token.NewFileSet()
	var files []*ast.File
	for _, name := range pkg.GoFiles {
		f, err := parser.ParseFile(fset, filepath.Join(pkg.Dir, name), nil, parser.SkipObjectResolution)
		if err != nil {
			return fmt.Errorf("parse %s: %w", name, err)
		}
		files = append(files, f)
	}
	sizes := types.SizesFor("gc", runtime.GOARCH)
	if sizes == nil {
		return fmt.Errorf("unsupported architecture: %s", runtime.GOARCH)
	}
	config := types.Config{
		Sizes: sizes, IgnoreFuncBodies: true,
		Importer: importer.ForCompiler(fset, "gc", func(path string) (io.ReadCloser, error) {
			if mapped := pkg.ImportMap[path]; mapped != "" {
				path = mapped
			}
			return os.Open(exports[path])
		}),
	}
	checked, err := config.Check(pkg.ImportPath, fset, files, nil)
	if err != nil {
		return fmt.Errorf("type-check package: %w", err)
	}
	rows := []layout{}
	for _, name := range checked.Scope().Names() {
		obj, ok := checked.Scope().Lookup(name).(*types.TypeName)
		if !ok || obj.IsAlias() {
			continue
		}
		named, ok := obj.Type().(*types.Named)
		if !ok || named.TypeParams().Len() != 0 {
			continue
		}
		st, ok := named.Underlying().(*types.Struct)
		if !ok {
			continue
		}
		pos := fset.PositionFor(obj.Pos(), false)
		row := layout{Name: name, File: pos.Filename, Line: pos.Line, Size: sizes.Sizeof(st)}
		fields := make([]*types.Var, st.NumFields())
		row.Padding = row.Size
		for i := range fields {
			fields[i] = st.Field(i)
			row.Fields = append(row.Fields, fields[i].Name())
			row.Padding -= sizes.Sizeof(fields[i].Type())
		}
		// Put zero-size fields first (Go can pad the final one), then group
		// fields by alignment. Only suggest an order if its measured size wins.
		sort.SliceStable(fields, func(i, j int) bool {
			a, b := fields[i].Type(), fields[j].Type()
			if (sizes.Sizeof(a) == 0) != (sizes.Sizeof(b) == 0) {
				return sizes.Sizeof(a) == 0
			}
			return sizes.Alignof(a) > sizes.Alignof(b)
		})
		row.Proposed = sizes.Sizeof(types.NewStruct(fields, nil))
		if row.Proposed < row.Size {
			for _, f := range fields {
				row.Order = append(row.Order, f.Name())
			}
		} else {
			row.Proposed = row.Size
		}
		rows = append(rows, row)
	}
	return json.NewEncoder(os.Stdout).Encode(map[string]any{"arch": runtime.GOARCH, "rows": rows})
}
