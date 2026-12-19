// Run with go run layout.go [-arch=386] [-injected] ./package ... . Standard library only.
package main

import (
	"bytes"
	"crypto/sha256"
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
	"strings"
)

type packageInfo struct {
	ImportPath, Export, Dir string
	DepOnly                 bool
	GoFiles, CgoFiles       []string
	ImportMap               map[string]string
	Error                   *struct{ Err string }
}

type layout struct {
	Name, File                             string
	Line, Column                           int
	Size, Proposed, Padding                int64
	Fields, Order                          []string
	Offsets, Widths, NewOffsets, NewWidths []int64
	Reason                                 string `json:",omitempty"`
	Edit                                   *edit  `json:",omitempty"`
	Injected                               bool   `json:",omitempty"`
}

type edit struct {
	Offset        int
	Before, After string
	Guard         string
	Files         []string
}

func main() {
	targets := os.Args[1:]
	if len(targets) > 1 && targets[0] == "-verify" {
		// Read from disk again after the confirmation. This sees new files
		// even when they are ignored by the IDE or Git.
		for _, dir := range targets[1:] {
			if !filepath.IsLocal(dir) {
				os.Exit(1)
			}
			g := snapshot(dir, nil)
			if g.digest == "" || g.reason != "" {
				os.Exit(1)
			}
			fmt.Println(g.digest)
		}
		return
	}
	arch := runtime.GOARCH
	if len(targets) > 0 && strings.HasPrefix(targets[0], "-arch=") {
		arch = strings.TrimPrefix(targets[0], "-arch=")
		targets = targets[1:]
		if types.SizesFor("gc", arch) == nil {
			fmt.Fprintln(os.Stderr, "unsupported Go architecture")
			os.Exit(2)
		}
	}
	injected := len(targets) > 0 && targets[0] == "-injected"
	if injected {
		targets = targets[1:]
	}
	if len(targets) == 0 {
		fmt.Fprintln(os.Stderr, "expected a package")
		os.Exit(2)
	}
	if err := inspect(targets, injected, arch); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func inspect(targets []string, injected bool, arch string) error {
	args := []string{"list", "-e", "-deps", "-export", "-json=ImportPath,Export,Dir,DepOnly,GoFiles,CgoFiles,ImportMap,Error", "--"}
	cmd := exec.Command("go", append(args, targets...)...)
	cmd.Stderr = os.Stderr
	out, err := cmd.Output()
	if err != nil {
		return fmt.Errorf("list package exports: %w", err)
	}
	decoder := json.NewDecoder(bytes.NewReader(out))
	exports := make(map[string]string)
	var packages []packageInfo
	for {
		var item packageInfo
		if err := decoder.Decode(&item); errors.Is(err, io.EOF) {
			break
		} else if err != nil {
			return fmt.Errorf("decode package: %w", err)
		}
		exports[item.ImportPath] = item.Export
		if !item.DepOnly {
			packages = append(packages, item)
		}
	}
	var skipped []string
	if len(packages) == 0 {
		skipped = append(skipped, "No buildable packages matched "+strings.Join(targets, ", "))
	}
	rows := []layout{}
	for _, pkg := range packages {
		if err := inspectPackage(pkg, exports, injected, arch, &rows, &skipped); err != nil {
			skipped = append(skipped, fmt.Sprintf("%s: %v", pkg.ImportPath, err))
		}
	}
	return json.NewEncoder(os.Stdout).Encode(map[string]any{"arch": arch, "rows": rows, "skipped": skipped})
}

func inspectPackage(pkg packageInfo, exports map[string]string, injected bool, arch string, rows *[]layout, skipped *[]string) error {
	if pkg.Error != nil {
		return errors.New(pkg.Error.Err)
	}
	if len(pkg.CgoFiles) != 0 || len(pkg.GoFiles) == 0 {
		return errors.New("requires non-test Go files and no cgo files")
	}
	fset := token.NewFileSet()
	var files []*ast.File
	sources := make(map[string][]byte)
	for _, name := range pkg.GoFiles {
		path := filepath.Join(pkg.Dir, name)
		data, err := os.ReadFile(path)
		if err != nil {
			return fmt.Errorf("read %s: %w", name, err)
		}
		f, err := parser.ParseFile(fset, path, data, parser.SkipObjectResolution|parser.ParseComments)
		if err != nil {
			return fmt.Errorf("parse %s: %w", name, err)
		}
		sources[path] = data
		files = append(files, f)
	}
	for _, file := range files {
		named := make(map[*ast.StructType]bool)
		for _, decl := range file.Decls {
			if group, ok := decl.(*ast.GenDecl); ok && group.Tok == token.TYPE {
				for _, spec := range group.Specs {
					t := spec.(*ast.TypeSpec)
					if st, ok := t.Type.(*ast.StructType); ok {
						named[st] = true
						if t.TypeParams != nil || t.Assign.IsValid() {
							*skipped = append(*skipped, fmt.Sprintf("%s:%d · %s is generic or an alias", filepath.Base(fset.Position(t.Pos()).Filename), fset.Position(t.Pos()).Line, t.Name))
						}
					}
				}
			}
		}
		count := 0
		ast.Inspect(file, func(n ast.Node) bool {
			if st, ok := n.(*ast.StructType); ok && !named[st] {
				count++
			}
			return true
		})
		if count > 0 {
			*skipped = append(*skipped, fmt.Sprintf("%s · %d local or anonymous struct declarations", filepath.Base(fset.Position(file.Pos()).Filename), count))
		}
	}
	start := len(*rows)
	sizes := types.SizesFor("gc", arch)
	if sizes == nil {
		return fmt.Errorf("unsupported architecture: %s", runtime.GOARCH)
	}
	config := types.Config{
		Sizes: sizes,
		Importer: importer.ForCompiler(fset, "gc", func(path string) (io.ReadCloser, error) {
			if mapped := pkg.ImportMap[path]; mapped != "" {
				path = mapped
			}
			return os.Open(exports[path])
		}),
	}
	if err := collect(&config, pkg.ImportPath, fset, files, sources, 0, rows); err != nil {
		return err
	}
	if arch != runtime.GOARCH {
		for i := start; i < len(*rows); i++ {
			(*rows)[i].Edit = nil
			(*rows)[i].Reason = "Alternate architecture estimate using the current build's source files. Preview only."
		}
	}
	if injected {
		for _, file := range files {
			inspectStrings(&config, fset, file, rows)
		}
	}
	return nil
}

// Recognize explicitly marked Go snippets. Type-check each in isolation and
// map positions back to its raw string. Never execute or rewrite a snippet.
func inspectStrings(config *types.Config, fset *token.FileSet, file *ast.File, rows *[]layout) {
	marked := make(map[int]bool)
	for _, group := range file.Comments {
		for _, comment := range group.List {
			if strings.EqualFold(strings.TrimSpace(strings.TrimPrefix(comment.Text, "//")), "language=Go") {
				marked[fset.PositionFor(comment.End(), false).Line+1] = true
			}
		}
	}
	ast.Inspect(file, func(node ast.Node) bool {
		lit, ok := node.(*ast.BasicLit)
		if !ok || lit.Kind != token.STRING || !strings.HasPrefix(lit.Value, "`") {
			return true
		}
		pos := fset.PositionFor(lit.Pos(), false)
		if !marked[pos.Line] {
			return false
		}
		src := lit.Value[1 : len(lit.Value)-1]
		offset := pos.Line - 1
		if !strings.HasPrefix(strings.TrimSpace(src), "package ") {
			src = "package snippet\n" + src
			offset--
		}
		part, err := parser.ParseFile(fset, pos.Filename, src, parser.SkipObjectResolution)
		if err == nil {
			start := len(*rows)
			if err := collect(config, "snippet", fset, []*ast.File{part}, nil, offset, rows); err != nil {
				return false // Incomplete snippets may refer to other declarations.
			}
			for i := start; i < len(*rows); i++ {
				if (*rows)[i].Line == pos.Line {
					(*rows)[i].Column += pos.Column // include the opening backtick
				}
			}
		}
		return false
	})
}

// Bind a proposal to the entire package directory, including tests and sources
// excluded by the current build. Do not copy their contents into the report.
type packageGuard struct {
	digest    string
	files     []string
	unchecked [][]byte
	reason    string
}

func snapshot(dir string, sources map[string][]byte) packageGuard {
	var g packageGuard
	files, err := os.ReadDir(dir)
	if err != nil {
		return g
	}
	hash := sha256.New()
	var bytesRead int
	for _, file := range files {
		name := file.Name()
		if strings.HasSuffix(name, ".s") {
			g.reason = "Assembly may depend on field offsets."
		}
		if !strings.HasSuffix(name, ".go") {
			continue
		}
		if !file.Type().IsRegular() || len(g.files) >= 256 {
			return g
		}
		path := filepath.Join(dir, name)
		data, ok := sources[path]
		if !ok {
			data, err = os.ReadFile(path)
			if err != nil {
				return g
			}
			g.unchecked = append(g.unchecked, data)
		}
		bytesRead += len(data)
		if bytesRead > 8<<20 {
			return g
		}
		g.files = append(g.files, name)
		fmt.Fprintf(hash, "%d:%s:%x\n", len(name), name, sha256.Sum256(data))
	}
	g.digest = fmt.Sprintf("%x", hash.Sum(nil))
	return g
}

func collect(config *types.Config, path string, fset *token.FileSet, files []*ast.File, sources map[string][]byte, offset int, rows *[]layout) error {
	info := types.Info{Types: make(map[ast.Expr]types.TypeAndValue), Defs: make(map[*ast.Ident]types.Object)}
	checked, err := config.Check(path, fset, files, &info)
	if err != nil {
		return fmt.Errorf("type-check package: %w", err)
	}
	// Include implicit elements in []T{{...}} and aliases. Changing field
	// order could silently change values even if the package still compiles.
	positional := make(map[types.Type]bool)
	for expr, tv := range info.Types {
		if lit, ok := expr.(*ast.CompositeLit); ok && len(lit.Elts) > 0 {
			if _, keyed := lit.Elts[0].(*ast.KeyValueExpr); !keyed {
				t := types.Unalias(tv.Type)
				if pointer, ok := t.(*types.Pointer); ok {
					t = types.Unalias(pointer.Elem())
				}
				positional[t] = true
			}
		}
	}
	var guard packageGuard
	for file := range sources {
		guard = snapshot(filepath.Dir(file), sources)
		break
	}
	// A second defined type has a different identity even though changing
	// the original struct changes the order of both types' fields.
	related := make(map[types.Type]bool)
	for _, def := range info.Defs {
		if t, ok := def.(*types.TypeName); ok {
			if t.IsAlias() {
				typ := types.Unalias(t.Type())
				if ptr, ok := typ.(*types.Pointer); ok {
					typ = types.Unalias(ptr.Elem())
				}
				related[typ] = true
			}
		}
	}
	// Defined types can be local to a function. Group them by the actual
	// underlying declaration, not just package scope or spelling.
	owners := make(map[*types.Struct][]*types.Named)
	for _, def := range info.Defs {
		if t, ok := def.(*types.TypeName); ok && !t.IsAlias() {
			if n, ok := t.Type().(*types.Named); ok {
				if st, ok := n.Underlying().(*types.Struct); ok {
					owners[st] = append(owners[st], n)
				}
			}
		}
	}
	for _, imported := range checked.Imports() {
		switch imported.Path() {
		case "unsafe", "reflect", "encoding/binary":
			guard.reason = "This package may depend on field order or offsets."
		}
	}
	sizes := config.Sizes
	decls := make(map[token.Pos]*ast.StructType)
	for _, file := range files {
		if sources == nil || ast.IsGenerated(file) {
			continue
		}
		for _, decl := range file.Decls {
			if group, ok := decl.(*ast.GenDecl); ok && group.Tok == token.TYPE {
				for _, spec := range group.Specs {
					t := spec.(*ast.TypeSpec)
					decls[t.Name.Pos()], _ = t.Type.(*ast.StructType)
				}
			}
		}
	}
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
		row := layout{Name: name, File: pos.Filename, Line: pos.Line + offset, Column: pos.Column,
			Size: sizes.Sizeof(st), Injected: sources == nil}
		fields := make([]*types.Var, st.NumFields())
		row.Padding = row.Size
		for i := range fields {
			fields[i] = st.Field(i)
			row.Fields = append(row.Fields, fields[i].Name())
			width := sizes.Sizeof(fields[i].Type())
			row.Widths = append(row.Widths, width)
			row.Padding -= width
		}
		row.Offsets = sizes.Offsetsof(fields)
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
			row.NewOffsets = sizes.Offsetsof(fields)
			for _, f := range fields {
				row.Order = append(row.Order, f.Name())
				row.NewWidths = append(row.NewWidths, sizes.Sizeof(f.Type()))
			}
			decl := decls[obj.Pos()]
			switch {
			case sources == nil:
				row.Reason = "Injected source is preview-only."
			case decl == nil:
				row.Reason = "Generated or indirect declaration."
			case obj.Exported() && checked.Name() != "main":
				row.Reason = "Exported types can have positional constructors outside the workspace."
			case positional[named] || related[named] || len(owners[st]) > 1:
				row.Reason = "A positional constructor, alias or derived type depends on this layout."
			case guard.digest == "" || guard.reason != "":
				row.Reason = guard.reason
				if row.Reason == "" {
					row.Reason = "Could not verify all package sources within the safety limit."
				}
			default:
				for _, data := range guard.unchecked {
					if bytes.Contains(data, []byte(name)) {
						row.Reason = "Tests or files excluded from this build reference the type."
						break
					}
				}
				if row.Reason == "" {
					row.Edit = reorder(fset, decl, sources[pos.Filename], row.Order)
					if row.Edit != nil {
						row.Edit.Guard, row.Edit.Files = guard.digest, guard.files
					} else {
						row.Reason = "Complex declarations need a manual edit to preserve formatting and comments."
					}
				}
			}
		} else {
			row.Proposed = row.Size
		}
		*rows = append(*rows, row)
	}
	return nil
}

// A batch edit only permutes complete, consecutive, single-field lines. Leave
// embedded fields, comments, grouped declarations and unusual layouts for review.
func reorder(fset *token.FileSet, st *ast.StructType, data []byte, order []string) *edit {
	file := fset.File(st.Pos())
	first := file.Line(st.Fields.Opening) + 1
	if file.Line(st.Fields.Closing) != first+len(order) || len(st.Fields.List) != len(order) {
		return nil
	}
	start := file.Offset(file.LineStart(first))
	lines := make(map[string]string)
	end := start
	for i, field := range st.Fields.List {
		if len(field.Names) != 1 || field.Names[0].Name == "_" || field.Doc != nil || field.Comment != nil ||
			file.Line(field.Pos()) != first+i || file.Line(field.End()) != first+i {
			return nil
		}
		next := file.Offset(file.LineStart(first + i + 1))
		if len(bytes.TrimSpace(data[end:file.Offset(field.Pos())])) != 0 ||
			len(bytes.TrimSpace(data[file.Offset(field.End()):next])) != 0 {
			return nil
		}
		lines[field.Names[0].Name] = string(data[end:next])
		end = next
	}
	var after strings.Builder
	for _, name := range order {
		after.WriteString(lines[name])
	}
	return &edit{Offset: start, Before: string(data[start:end]), After: after.String()}
}
