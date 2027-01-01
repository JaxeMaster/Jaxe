# Loaded only on demand. The exported launcher runs in Windows PowerShell 5.1.
function Initialize-CharacterReader {
    if ('JaxePreview.CharacterModel' -as [type]) { return }
    $refs = @('System.Core', 'System.Web.Extensions', 'System.Xaml', 'System.IO.Compression',
        [Windows.Media.Media3D.Point3D].Assembly.Location,
        [Windows.Point].Assembly.Location)
    Add-Type -ReferencedAssemblies $refs -ErrorAction Stop -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Media.Media3D;
using Map = System.Collections.Generic.Dictionary<string, object>;

namespace JaxePreview {
    // Self-contained glTF 2.0, triangle primitives. No URI resolution or plugin dispatch.
    public sealed class CharacterModel {
        const int MiB = 1024 * 1024;
        const int MaxFile = 384 * MiB;
        readonly byte[] data;
        readonly Map doc;
        readonly int bin, length;
        readonly Map[] nodes;
        readonly int[] parents;
        readonly Matrix3D[] local, world;
        readonly TransformParts[] basis;
        readonly List<int> order = new List<int>();
        readonly List<Part> parts = new List<Part>();
        readonly Dictionary<int, Material> materials = new Dictionary<int, Material>();
        readonly Dictionary<int, ImageBrush> images = new Dictionary<int, ImageBrush>();
        readonly Dictionary<int, Skin> skins = new Dictionary<int, Skin>();
        readonly HashSet<int> weighted = new HashSet<int>();
        readonly HashSet<int> joints = new HashSet<int>();
        readonly List<int> poseNodes = new List<int>();
        readonly Dictionary<string,int> body = new Dictionary<string,int>();
        public int MatchedCount { get { return body.Count; } }
        public bool CanTestArms { get { return body.ContainsKey("L.lowerarm") && body.ContainsKey("R.lowerarm"); } }
        int decodedPixels;
        public string Name { get; private set; }
        public string[] Bones { get; private set; }
        public int PreferredBone { get; private set; }
        public int VertexCount { get; private set; }
        public int TriangleCount { get; private set; }
        public int JointCount { get { return joints.Count; } }
        public int TextureCount { get; private set; }
        public int AnimationCount { get { return Clips.Length; } }
        public string[] Clips { get; private set; }
        public double FrontAngle { get; private set; }
        public int MorphCount { get; private set; }
        public int WeightedVertices { get; private set; }
        public double Height { get; private set; }
        public Point3D Center { get; private set; }
        public double Span { get; private set; }

        static void Check(bool ok, string issue) {
            if (!ok) throw new InvalidDataException(issue);
        }
        static object Get(Map m, string key) {
            object v;
            return m.TryGetValue(key, out v) ? v : null;
        }
        static Map Obj(object o) {
            Check(o is Map, "Expected an object.");
            return (Map)o;
        }
        static object[] ArrayOf(Map m, string key) {
            object a = Get(m,key);
            if (a == null) return empty;
            Check(a is object[], "Invalid " + key + " array.");
            return (object[])a;
        }
        static readonly object[] empty = new object[0];
        static int Index(object o, int limit) {
            Check(o is int && (int)o >= 0 && (int)o < limit, "Index outside array.");
            return (int)o;
        }
        static int Int(Map m, string key, int fallback = -1) {
            return m.ContainsKey(key) ? Index(m[key], int.MaxValue) : fallback;
        }
        Map Item(string key, int i) {
            object[] a = ArrayOf(doc, key);
            Check(i >= 0 && i < a.Length, "Invalid " + key + " reference.");
            return Obj(a[i]);
        }
        static double Finite(double x) {
            Check(Math.Abs(x) <= 1e9, "Invalid coordinate.");
            return x;
        }
        static double[] Vector(Map m, string key, params double[] values) {
            if (!m.ContainsKey(key)) return values;
            object[] a = ArrayOf(m,key);
            Check(a.Length == values.Length, "Invalid " + key + " dimensions.");
            for (int i = 0; i < a.Length; ++i) {
                Check(a[i] is double || a[i] is decimal || a[i] is int, "Invalid vector value.");
                values[i] = Finite(Convert.ToDouble(a[i], CultureInfo.InvariantCulture));
            }
            return values;
        }

        const string Signature = "JAXE-GLB-1\n";
        static string ReadHeader(BinaryReader reader) {
            Check(Encoding.ASCII.GetString(reader.ReadBytes(Signature.Length)) == Signature,
                  "Unrecognized preview file. The file was left alone.");
            int n = reader.ReadUInt16();
            Check(n > 0 && n <= 1024, "Invalid preview name.");
            return Encoding.UTF8.GetString(reader.ReadBytes(n));
        }
        static CharacterModel OpenZip(Stream file) {
            Check(file.Length <= 512L*MiB, "ZIP exceeds 512 MiB.");
            // Read only the single GLB. Never turn entry names into paths on disk.
            using (var zip = new ZipArchive(file,ZipArchiveMode.Read,true)) {
                ZipArchiveEntry model = null;
                foreach (var e in zip.Entries) {
                    if (!e.FullName.EndsWith(".glb",StringComparison.OrdinalIgnoreCase)) continue;
                    Check(model == null, "Several GLBs found. Choose one GLB separately.");
                    model=e;
                }
                Check(model != null, "No GLB found in the ZIP.");
                Check(model.Length >= 28 && model.Length <= MaxFile, "Expected a GLB up to 384 MiB.");
                using (var input=model.Open())
                using (var reader=new BinaryReader(input)) {
                    byte[] content = reader.ReadBytes((int)model.Length);
                    Check(content.Length == model.Length && input.ReadByte()==-1, "Invalid GLB entry length.");
                    return new CharacterModel(content,Path.GetFileName(model.FullName));
                }
            }
        }
        public static Task<CharacterModel> Open(string path, bool saved) {
            return Task.Run(() => {
                string ext=Path.GetExtension(path).ToLowerInvariant();
                Check(saved || ext==".glb" || ext==".zip", "Choose a GLB or ZIP.");
                using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                using (var reader = new BinaryReader(stream)) {
                    if (!saved && ext==".zip") return OpenZip(stream);
                    string name = saved ? ReadHeader(reader) : Path.GetFileName(path);
                    long bytes = stream.Length-stream.Position;
                    Check(bytes >= 28 && bytes <= MaxFile, "Expected a GLB up to 384 MiB.");
                    return new CharacterModel(reader.ReadBytes((int)bytes), name);
                }
            });
        }

        CharacterModel(byte[] bytes, string name) {
            data = bytes;
            Name = name;
            Check(BitConverter.ToUInt32(data,0) == 0x46546c67 && BitConverter.ToUInt32(data,4) == 2 &&
                  BitConverter.ToUInt32(data,8) == data.Length, "Expected binary glTF 2.0.");
            int size = BitConverter.ToInt32(data,12);
            Check(size > 0 && size <= 12 * MiB && size % 4 == 0 && size <= data.Length - 28 &&
                  BitConverter.ToUInt32(data,16) == 0x4e4f534a, "Invalid GLB JSON chunk.");
            var json = new JavaScriptSerializer { MaxJsonLength = size, RecursionLimit = 64 };
            doc = Obj(json.DeserializeObject(new UTF8Encoding(false,true).GetString(data,20,size)));
            Check((Get(Obj(Get(doc,"asset")), "version") as string) == "2.0", "Expected glTF 2.0.");
            foreach (var ext in ArrayOf(doc,"extensionsRequired")) {
                Check((ext as string) == "KHR_materials_unlit", "Unsupported extension: " + ext);
            }
            bin = size + 28;
            int binSize = BitConverter.ToInt32(data,bin-8);
            Check(BitConverter.ToUInt32(data,bin-4) == 0x004e4942 && binSize == data.Length-bin &&
                  binSize % 4 == 0, "Invalid GLB binary chunk.");
            Map buffer = Item("buffers",0);
            length = Int(buffer,"byteLength");
            Check(ArrayOf(doc,"buffers").Length == 1 && !buffer.ContainsKey("uri") &&
                  length > 0 && length <= binSize && binSize-length <= 3, "Embed the buffer in the GLB.");
            foreach (var image in ArrayOf(doc,"images"))
                Check(!Obj(image).ContainsKey("uri"), "Embed all images as GLB buffer views.");

            object[] all = ArrayOf(doc,"nodes");
            Check(all.Length > 0 && all.Length <= 8192, "Invalid node count.");
            nodes = Array.ConvertAll(all, Obj);
            parents = new int[nodes.Length];
            local = new Matrix3D[nodes.Length];
            world = new Matrix3D[nodes.Length];
            basis = new TransformParts[nodes.Length];
            for (int i = 0; i < nodes.Length; ++i) parents[i] = -2;
            foreach (object root in ArrayOf(Item("scenes", Int(doc,"scene",0)), "nodes"))
                Visit(Index(root,nodes.Length), -1, 0);
            foreach (int i in order) {
                int mesh = Int(nodes[i],"mesh");
                if (mesh < 0) continue;
                Skin skin = nodes[i].ContainsKey("skin") ? GetSkin(Int(nodes[i],"skin")) : null;
                foreach (object primitive in ArrayOf(Item("meshes",mesh),"primitives"))
                    AddPart(Obj(primitive), i, skin);
            }
            Check(parts.Count > 0, "No triangle meshes in the selected scene.");
            TextureCount=images.Count;
            // Preserve scene order within each pass. Opaque clothing and skin must
            // fill the depth buffer before translucent hair and decals are drawn.
            var overlays = parts.FindAll(p => p.Blend);
            parts.RemoveAll(p => p.Blend);
            parts.AddRange(overlays);
            // Name matches only. Ambiguous names cannot drive a paired pose.
            var duplicate = new HashSet<string>();
            var moving = new HashSet<int>();
            foreach (int w in weighted)
                for (int j=w; j>=0 && moving.Add(j); j=parents[j]) { }
            foreach (int j in joints) {
                if (!moving.Contains(j)) continue;
                string role = BodyRole(Get(nodes[j],"name") as string);
                if (role == null) continue;
                if (body.ContainsKey(role)) duplicate.Add(role);
                else body.Add(role,j);
            }
            foreach (string role in duplicate) body.Remove(role);
            var labels = new List<string>();
            int best = -1;
            foreach (int j in order) {
                if (!weighted.Contains(j)) continue;
                var label = Get(nodes[j],"name") as string ?? "Joint";
                if (label.Length > 80) label = label.Substring(0,80);
                string key = label.ToLowerInvariant().Replace("_","").Replace(" ","");
                int score = key.Contains("forearm") || key.Contains("lowerarm") || key.Contains("elbow") ? 3 :
                    key.Contains("upperarm") || key.Contains("arm") ? 2 : key.Contains("head") ? 1 : 0;
                if (score > best) { best = score; PreferredBone = labels.Count; }
                poseNodes.Add(j);
                labels.Add(label + "  [" + j + "]");
            }
            Bones = labels.ToArray();
            object[] animations = ArrayOf(doc,"animations");
            Check(animations.Length <= 1024, "Too many clips.");
            Clips = new string[animations.Length];
            for (int i=0; i<Clips.Length; ++i) {
                string text = Get(Obj(animations[i]),"name") as string;
                if (String.IsNullOrWhiteSpace(text)) text = "#" + (i+1);
                Clips[i] = text.Length > 96 ? text.Substring(0,96) : text;
            }
            Rest = Pose(-1,0);
            int left, right;
            if (body.TryGetValue("L.upperarm",out left) && body.TryGetValue("R.upperarm",out right)) {
                // Face the camera using the shoulders. Leave the file's coordinate system alone.
                double dx = world[left].OffsetX - world[right].OffsetX;
                double dz = world[left].OffsetZ - world[right].OffsetZ;
                if (dx*dx + dz*dz > 1e-10) FrontAngle = Math.Atan2(-dz,dx);
            }
            Rect3D box = Rest.Bounds;
            Height = box.SizeY;
            Span = Math.Max(Math.Max(box.SizeX,box.SizeZ), Height);
            Check(Span > 0 && Span < 1e8, "Invalid scene bounds.");
            Center = new Point3D(box.X + box.SizeX/2, box.Y + box.SizeY/2, box.Z + box.SizeZ/2);
        }

        // A small neutral vocabulary for checking imported rigs, independent of node order.
        // Prefixes and side suffixes vary between common glTF exporters.
        static string BodyRole(string label) {
            if (String.IsNullOrEmpty(label) || label.Length > 256) return null;
            string key = label.Substring(label.LastIndexOf(':')+1).ToLowerInvariant()
                .Replace("_","").Replace("-","").Replace(".","").Replace(" ","");
            foreach (string prefix in new[]{"mixamorig","ccbase","skel","jbip","bip001","def"}) {
                if (key.StartsWith(prefix,StringComparison.Ordinal)) { key = key.Substring(prefix.Length); break; }
            }
            if (key=="hips" || key=="pelvis") return "hips";
            if (key=="spine" || key=="spine01" || key=="spine0") return "spine";
            if (key=="head") return "head";
            foreach (bool suffix in new[]{false,true}) foreach (string side in new[]{"left","right","l","r"}) {
                string part;
                if (!suffix && key.StartsWith(side,StringComparison.Ordinal)) part = key.Substring(side.Length);
                else if (suffix && key.EndsWith(side,StringComparison.Ordinal)) part = key.Substring(0,key.Length-side.Length);
                else continue;
                string s = side[0]=='l' ? "L." : "R.";
                switch (part) {
                    case "upperarm": case "arm": return s+"upperarm";
                    case "forearm": case "lowerarm": case "elbow": return s+"lowerarm";
                    case "hand": case "wrist": return s+"hand";
                    case "upperleg": case "upleg": case "thigh": return s+"upperleg";
                    case "lowerleg": case "leg": case "calf": case "shin": return s+"lowerleg";
                    case "foot": case "ankle": return s+"foot";
                }
            }
            return null;
        }

        // glTF uses column vectors. WPF uses row vectors, so multiply child before parent.
        static Matrix3D Matrix(double[] v) {
            Check(v[3]==0 && v[7]==0 && v[11]==0 && v[15]==1, "Expected an affine transform.");
            return new Matrix3D(v[0],v[1],v[2],0,v[4],v[5],v[6],0,v[8],v[9],v[10],0,v[12],v[13],v[14],1);
        }
        void Visit(int i, int parent, int depth) {
            Check(depth < 128 && parents[i] == -2, "Invalid scene hierarchy.");
            order.Add(i);
            parents[i] = parent;
            Map n = nodes[i];
            Matrix3D m = Matrix3D.Identity;
            if (n.ContainsKey("matrix")) m = Matrix(Vector(n,"matrix",new double[16]));
            else {
                var s = Vector(n,"scale",1,1,1);
                var r = Vector(n,"rotation",0,0,0,1);
                var t = Vector(n,"translation",0,0,0);
                basis[i] = new TransformParts {
                    Scale=new Vector3D(s[0],s[1],s[2]), Translation=new Vector3D(t[0],t[1],t[2]),
                    Rotation=Unit(new Quaternion(r[0],r[1],r[2],r[3]))
                };
                m = basis[i].Compose();
            }
            local[i] = m;
            foreach (object child in ArrayOf(n,"children")) Visit(Index(child,nodes.Length), i, depth+1);
        }

        struct View {
            public int Start, Size, Stride;
        }
        View BufferView(int i) {
            Map v = Item("bufferViews",i);
            int start = Int(v,"byteOffset",0), size = Int(v,"byteLength"), stride = Int(v,"byteStride",0);
            Check(Int(v,"buffer") == 0 && size > 0 && (long)start + size <= length &&
                  stride <= 252 && stride % 4 == 0, "Invalid buffer range or stride.");
            return new View { Start=bin+start, Size=size, Stride=stride };
        }
        struct Access {
            public int Count, Component, Start, Stride, Width;
            public bool Normalized;
            public byte[] Bytes;
            public double Read(int row, int col) {
                int at = Start + row*Stride + col*Width;
                switch (Component) {
                    case 5121: return Bytes[at] / (Normalized ? 255.0 : 1);
                    case 5123: return BitConverter.ToUInt16(Bytes,at) / (Normalized ? 65535.0 : 1);
                    case 5125: return BitConverter.ToUInt32(Bytes,at);
                    default: return Finite(BitConverter.ToSingle(Bytes,at));
                }
            }
        }
        Access ReadAccess(int id, string type, int columns, int count, string usage) {
            Map a = Item("accessors",id);
            int component = Int(a,"componentType"), rows = Int(a,"count"), offset = Int(a,"byteOffset",0);
            bool norm = true.Equals(Get(a,"normalized"));
            bool small = component == 5121 || component == 5123;
            bool valid = (usage == "joint") ? small && !norm :
                         (usage == "index") ? (small || component == 5125) && !norm :
                         (component == 5126 && !norm) || (small && norm && (usage=="weight" || usage=="uv"));
            Check(valid && (string)Get(a,"type") == type && !a.ContainsKey("sparse") &&
                  rows > 0 && (count == -1 || count == rows), "Unsupported " + usage + " accessor.");
            View v = BufferView(Int(a,"bufferView"));
            int width = component == 5121 ? 1 : component == 5123 ? 2 : 4;
            int stride = v.Stride == 0 ? columns*width : v.Stride;
            Check(stride >= columns*width && offset + (long)(rows-1)*stride + columns*width <= v.Size,
                  "Accessor outside its buffer view.");
            return new Access { Count=rows, Component=component, Start=v.Start+offset, Stride=stride,
                                Width=width, Normalized=norm, Bytes=data };
        }
        sealed class Skin {
            public int[] Joints;
            public Matrix3D[] Inverse, Palette;
        }
        int totalJoints;
        Skin GetSkin(int id) {
            Skin skin;
            if (skins.TryGetValue(id,out skin)) return skin;
            Map s = Item("skins",id);
            object[] js = ArrayOf(s,"joints");
            totalJoints += js.Length;
            Check(js.Length > 0 && totalJoints <= 32768, "Invalid skin size.");
            skin = new Skin { Joints=new int[js.Length], Inverse=new Matrix3D[js.Length], Palette=new Matrix3D[js.Length] };
            Access ibm = new Access();
            if (s.ContainsKey("inverseBindMatrices"))
                ibm = ReadAccess(Int(s,"inverseBindMatrices"), "MAT4",16,js.Length,"bind matrix");
            var values = new double[16];
            for (int j=0; j<js.Length; ++j) {
                int n = Index(js[j],nodes.Length);
                Check(parents[n] != -2, "Joint outside the active scene.");
                joints.Add(n);
                skin.Joints[j] = n;
                skin.Inverse[j] = Matrix3D.Identity;
                if (ibm.Count != 0) {
                    for (int k=0; k<16; ++k) values[k] = ibm.Read(j,k);
                    skin.Inverse[j] = Matrix(values);
                }
            }
            skins.Add(id,skin);
            return skin;
        }

        ImageBrush Texture(int tex, int limit=1024) {
            int id = Int(Item("textures",tex),"source");
            ImageBrush brush;
            if (images.TryGetValue(id,out brush)) return brush;
            Map img = Item("images",id);
            View v = BufferView(Int(img,"bufferView"));
            string type = Get(img,"mimeType") as string;
            bool png = type == "image/png" && v.Size >= 8 && BitConverter.ToUInt64(data,v.Start)==0x0a1a0a0d474e5089UL;
            bool jpg = type == "image/jpeg" && v.Size >= 3 && data[v.Start]==255 && data[v.Start+1]==216 && data[v.Start+2]==255;
            Check(png || jpg, "Expected embedded PNG or JPEG.");
            using (var stream = new MemoryStream(data,v.Start,v.Size,false)) {
                var decoder = BitmapDecoder.Create(stream,BitmapCreateOptions.IgnoreColorProfile,BitmapCacheOption.None);
                var frame = decoder.Frames[0];
                int w = frame.PixelWidth, h = frame.PixelHeight;
                Check(w > 0 && h > 0 && w <= 8192 && h <= 8192 && images.Count < 128, "Image limit exceeded.");
                stream.Position = 0;
                var bitmap = new BitmapImage();
                bitmap.BeginInit();
                bitmap.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
                bitmap.CacheOption = BitmapCacheOption.OnLoad;
                if (w >= h) bitmap.DecodePixelWidth = Math.Min(limit,w);
                else bitmap.DecodePixelHeight = Math.Min(limit,h);
                bitmap.StreamSource = stream;
                bitmap.EndInit();
                decodedPixels += bitmap.PixelWidth * bitmap.PixelHeight;
                Check(decodedPixels <= 48 * MiB, "Texture budget exceeded.");
                bitmap.Freeze();
                brush = new ImageBrush(bitmap) { TileMode=TileMode.Tile, ViewportUnits=BrushMappingMode.Absolute,
                                                 Viewport=new Rect(0,0,1,1) };
                brush.Freeze();
                images.Add(id,brush);
                return brush;
            }
        }
        Material MaterialFor(int id, out string uv) {
            uv = null;
            var pbr = new Map();
            if (id >= 0) {
                var mat = Item("materials",id);
                if (mat.ContainsKey("pbrMetallicRoughness")) pbr = Obj(mat["pbrMetallicRoughness"]);
            }
            Map texture = pbr.ContainsKey("baseColorTexture") ? Obj(pbr["baseColorTexture"]) : null;
            if (texture != null) uv = "TEXCOORD_" + Int(texture,"texCoord",0);
            Material result;
            if (materials.TryGetValue(id,out result)) return result;
            var c = Vector(pbr,"baseColorFactor",1,1,1,1);
            foreach (double f in c) Check(f >= 0 && f <= 1, "Invalid material color.");
            Color tint = Color.FromScRgb((float)c[3],(float)c[0],(float)c[1],(float)c[2]);
            if (texture == null) result = new DiffuseMaterial(new SolidColorBrush(tint));
            else result = new DiffuseMaterial(Texture(Int(texture,"index"))) { Color=tint, AmbientColor=tint };
            result.Freeze();
            materials.Add(id,result);
            return result;
        }

        sealed class Part {
            public int Node;
            public bool Mask;
            public Map Info;
            public Vector3D[] Normals;
            public bool Blend;
            public Skin Skin;
            public Point3D[] Points;
            public int[] Joint;
            public double[] Weight;
            public int Influences;
            public Int32Collection Indices;
            public PointCollection UV;
            public Material Material;
        }
        void AddPart(Map primitive, int node, Skin skin) {
            Check(parts.Count < 1024 && Int(primitive,"mode",4)==4, "Expected triangle meshes.");
            Map attrs = Obj(Get(primitive,"attributes"));
            Access pos = ReadAccess(Int(attrs,"POSITION"),"VEC3",3,-1,"position");
            int count = pos.Count;
            Check(count <= 500000-VertexCount, "Over 500,000 vertices.");
            VertexCount += count;
            MorphCount = Math.Max(MorphCount, ArrayOf(primitive,"targets").Length);
            var p = new Part { Node=node, Skin=skin, Points=new Point3D[count] };
            string uv;
            int material = Int(primitive,"material");
            p.Info = material<0 ? new Map() : Item("materials",material);
            if (attrs.ContainsKey("NORMAL")) {
                var normals=ReadAccess(Int(attrs,"NORMAL"),"VEC3",3,count,"normal");
                p.Normals=new Vector3D[count];
                for(int i=0;i<count;++i) p.Normals[i]=new Vector3D(normals.Read(i,0),normals.Read(i,1),normals.Read(i,2));
            }
            p.Material = MaterialFor(material,out uv);
            p.Blend = material>=0 && (Get(Item("materials",material),"alphaMode") as string)=="BLEND";
            p.Mask = material>=0 && (Get(Item("materials",material),"alphaMode") as string)=="MASK";
            Access tex = new Access();
            if (uv != null) {
                tex = ReadAccess(Int(attrs,uv),"VEC2",2,count,"uv");
                p.UV = new PointCollection(count);
            }
            for (int i=0; i<count; ++i) {
                p.Points[i] = new Point3D(pos.Read(i,0),pos.Read(i,1),pos.Read(i,2));
                if (uv != null) p.UV.Add(new Point(tex.Read(i,0),tex.Read(i,1)));
            }
            if (p.UV != null) p.UV.Freeze();
            Access indices = new Access();
            if (primitive.ContainsKey("indices")) indices = ReadAccess(Int(primitive,"indices"),"SCALAR",1,-1,"index");
            int size = indices.Count == 0 ? count : indices.Count;
            Check(size%3==0 && size/3 <= 1000000-TriangleCount, "Invalid triangle count.");
            TriangleCount += size/3;
            p.Indices = new Int32Collection(size);
            for (int i=0; i<size; ++i) {
                double index = indices.Count == 0 ? i : indices.Read(i,0);
                Check(index < count, "Triangle refers to a missing vertex.");
                p.Indices.Add((int)index);
            }
            p.Indices.Freeze();
            if (skin != null) {
                Check(!attrs.ContainsKey("JOINTS_2") && !attrs.ContainsKey("WEIGHTS_2") &&
                    attrs.ContainsKey("JOINTS_1") == attrs.ContainsKey("WEIGHTS_1"), "Unsupported influence sets.");
                p.Influences = attrs.ContainsKey("JOINTS_1") ? 8 : 4;
                p.Joint = new int[count*p.Influences];
                p.Weight = new double[p.Joint.Length];
                for (int set=0; set<p.Influences/4; ++set) {
                    Access js = ReadAccess(Int(attrs,"JOINTS_"+set),"VEC4",4,count,"joint");
                    Access ws = ReadAccess(Int(attrs,"WEIGHTS_"+set),"VEC4",4,count,"weight");
                    for (int i=0; i<count; ++i) for (int k=0; k<4; ++k) {
                        int at = i*p.Influences + set*4 + k;
                        int j = (int)js.Read(i,k);
                        double w = ws.Read(i,k);
                        Check(j < skin.Joints.Length && w>=0 && w<=1, "Invalid joint or weight.");
                        p.Joint[at] = j;
                        p.Weight[at] = w;
                        if (w>0) weighted.Add(skin.Joints[j]);
                    }
                }
                for (int i=0; i<p.Joint.Length; i+=p.Influences) {
                    double total = 0;
                    for (int k=0; k<p.Influences; ++k) total += p.Weight[i+k];
                    Check(total > 0, "Vertex has no joint weights.");
                    for (int k=0; k<p.Influences; ++k) p.Weight[i+k] /= total;
                }
                WeightedVertices += count;
            }
            parts.Add(p);
        }

        struct TransformParts {
            public Vector3D Scale, Translation;
            public Quaternion Rotation;
            public Matrix3D Compose() {
                Matrix3D m = Matrix3D.Identity;
                m.Scale(Scale);
                m.Rotate(Rotation);
                m.Translate(Translation);
                return m;
            }
        }
        static Quaternion Unit(Quaternion q) {
            Check(Math.Abs(q.X*q.X + q.Y*q.Y + q.Z*q.Z + q.W*q.W - 1) < 0.01, "Invalid rotation.");
            q.Normalize();
            return q;
        }
        struct Channel {
            public int Node;
            public string Path;
            public bool Step;
            public Access Times, Values;
            Quaternion Rotation(int i) {
                return Unit(new Quaternion(Values.Read(i,0), Values.Read(i,1), Values.Read(i,2), Values.Read(i,3)));
            }
            Vector3D VectorAt(int i) {
                return new Vector3D(Values.Read(i,0), Values.Read(i,1), Values.Read(i,2));
            }
            public void Sample(double seconds, ref TransformParts result) {
                int lo = 0, hi = Times.Count;
                while (lo+1 < hi) {
                    int mid = (lo + hi)/2;
                    if (Times.Read(mid,0) <= seconds) lo=mid;
                    else hi=mid;
                }
                double t = Times.Read(lo,0);
                double f = Step || hi == Times.Count || seconds <= t ? 0 : (seconds-t)/(Times.Read(hi,0)-t);
                if (Path == "rotation") {
                    var q = Rotation(lo);
                    result.Rotation = f == 0 ? q : Quaternion.Slerp(q, Rotation(hi), f, true);
                } else {
                    var v = VectorAt(lo);
                    if (f != 0) v += (VectorAt(hi)-v)*f;
                    if (Path == "translation") result.Translation=v;
                    else result.Scale=v;
                }
            }
        }
        Channel[] tracks;
        public double SelectClip(int index) {
            tracks = null;
            Map clip = Item("animations",index);
            object[] sources = ArrayOf(clip,"samplers"), channels = ArrayOf(clip,"channels");
            Check(channels.Length > 0 && channels.Length <= 8192, "Invalid channel count.");
            var result = new Channel[channels.Length];
            var unique = new HashSet<string>();
            double duration = 0;
            int remaining = 4000000;
            for (int i=0; i<channels.Length; ++i) {
                Map c = Obj(channels[i]), target = Obj(Get(c,"target"));
                Map sampler = Obj(sources[Index(Get(c,"sampler"),sources.Length)]);
                int n = Index(Get(target,"node"),nodes.Length);
                string path = Get(target,"path") as string;
                string mode = (Get(sampler,"interpolation") as string) ?? "LINEAR";
                Check(parents[n] != -2 && !nodes[n].ContainsKey("matrix") && unique.Add(n+"."+path),
                      "Invalid animation target.");
                Check(path == "translation" || path == "scale" || path == "rotation", "Only transform clips are supported.");
                Check(mode=="STEP" || mode=="LINEAR", "Only STEP and LINEAR tracks are supported.");
                Access times = ReadAccess(Int(sampler,"input"),"SCALAR",1,-1,"time");
                int columns = path=="rotation" ? 4 : 3;
                Access values = ReadAccess(Int(sampler,"output"),"VEC"+columns,columns,times.Count,"animation");
                Check(times.Count <= remaining, "Too many keyframes.");
                remaining -= times.Count;
                double last = -1;
                for (int j=0; j<times.Count; ++j) {
                    double time = times.Read(j,0);
                    Check(time >= 0 && time > last, "Invalid animation timestamps.");
                    last=time;
                }
                duration = Math.Max(last,duration);
                result[i] = new Channel { Node=n, Path=path, Times=times, Values=values, Step=mode=="STEP" };
            }
            tracks = result;
            return duration;
        }
        public Model3DGroup Frame(double seconds) {
            Check(tracks != null && seconds>=0 && seconds<=1e9, "Select a valid clip and time.");
            var pose = (TransformParts[])basis.Clone();
            foreach (var track in tracks) track.Sample(seconds,ref pose[track.Node]);
            foreach (int i in order) {
                Matrix3D m = nodes[i].ContainsKey("matrix") ? local[i] : pose[i].Compose();
                world[i] = parents[i]<0 ? m : m*world[parents[i]];
            }
            return SkinFrame();
        }

        public Model3DGroup Rest { get; private set; }
        // The paired test uses a common model-space axis, even if the two forearms
        // have different local axes. Child transforms inherit the rotation.
        public Model3DGroup Pose(int selection, double degrees) {
            if (degrees == 0 && Rest != null) return Rest;
            bool paired = selection == -2 && CanTestArms;
            int chosen = selection < 0 ? -1 : poseNodes[selection];
            foreach (int i in order) {
                Matrix3D m = local[i];
                if (i==chosen) m.RotatePrepend(new Quaternion(new Vector3D(0,0,1),degrees));
                world[i] = parents[i]<0 ? m : m*world[parents[i]];
                if (paired && (i==body["L.lowerarm"] || i==body["R.lowerarm"])) {
                    double angle = i==body["L.lowerarm"] ? degrees : -degrees;
                    // FrontAngle also turns the preview camera for rigs that
                    // face -Z. Use the same axis for a paired forearm bend.
                    var axis = new Vector3D(Math.Sin(FrontAngle),0,Math.Cos(FrontAngle));
                    world[i].RotateAt(new Quaternion(axis,angle),world[i].Transform(new Point3D()));
                }
            }
            return SkinFrame();
        }
        Model3DGroup SkinFrame() {
            foreach (Skin s in skins.Values)
                for (int j=0; j<s.Joints.Length; ++j) s.Palette[j] = s.Inverse[j]*world[s.Joints[j]];
            var group = new Model3DGroup();
            foreach (var part in parts) {
                var points = new Point3DCollection(part.Points.Length);
                var normals = new Vector3DCollection(part.Points.Length);
                for (int i=0; i<part.Points.Length; ++i) {
                    Point3D origin = part.Points[i], point = new Point3D();
                    Vector3D normal = new Vector3D();
                    if (part.Skin == null) {
                        point = world[part.Node].Transform(origin);
                        if(part.Normals!=null) normal=world[part.Node].Transform(part.Normals[i]);
                    }
                    else for (int k=0; k<part.Influences; ++k) {
                        int at = i*part.Influences+k;
                        double w = part.Weight[at];
                        if (w == 0) continue;
                        var pos = part.Skin.Palette[part.Joint[at]].Transform(origin);
                        if(part.Normals!=null) normal+=w*part.Skin.Palette[part.Joint[at]].Transform(part.Normals[i]);
                        point.X += w*pos.X; point.Y += w*pos.Y; point.Z += w*pos.Z;
                    }
                    Finite(point.X); Finite(point.Y); Finite(point.Z);
                    points.Add(point);
                    if(part.Normals!=null) {
                        if(normal.LengthSquared>1e-20) normal.Normalize();
                        normals.Add(normal);
                    }
                }
                var mesh = new MeshGeometry3D { Positions=points, TriangleIndices=part.Indices };
                if(part.Normals!=null) mesh.Normals=normals;
                if (part.UV != null) mesh.TextureCoordinates = part.UV;
                group.Children.Add(new GeometryModel3D(mesh,part.Material) { BackMaterial=part.Material });
            }
            group.Freeze();
            return group;
        }

        // Rest space, never the pose currently scrubbed in the viewer. Order is shared
        // with tools/lucia/rig.h. Keep up to eight skin weights for each vertex.
        static readonly string[] Roles = {
            "hips","spine","head",
            "L.upperarm","L.lowerarm","L.hand","R.upperarm","R.lowerarm","R.hand",
            "L.upperleg","L.lowerleg","L.foot","R.upperleg","R.lowerleg","R.foot"
        };
        const string RigHeader = "JAXERIG2";
        const string HandHeader = "JAXERIG3";
        // Optional per hand. A missing or ambiguous chain stays on the wrist.
        static readonly string[] Digits = { "thumb1","thumb2","index1","index2","index3",
            "middle1","middle2","middle3","ring1","ring2","ring3","pinky1","pinky2","pinky3" };
        int[] HandJoints(string side) {
            int wrist=body[side+".hand"];
            var result=new int[Digits.Length];
            for(int i=0;i<result.Length;i++) result[i]=-1;
            // Only inspect descendants of the mapped hand, including unweighted
            // knuckles. An unrelated mesh can have similarly named nodes.
            var inHand=new bool[nodes.Length];
            foreach(int i in order) {
                inHand[i]=i==wrist || (parents[i]>=0 && inHand[parents[i]]);
                if (!inHand[i] || !joints.Contains(i)) continue;
                string label=Get(nodes[i],"name") as string;
                if (String.IsNullOrEmpty(label) || label.Length>256) continue;
                string key=label.ToLowerInvariant().Replace("_","").Replace("-","").Replace(".","");
                for(int j=0;j<result.Length;j++) {
                    if (!key.EndsWith("hand"+Digits[j],StringComparison.Ordinal) ||
                        key.EndsWith("inhand"+Digits[j],StringComparison.Ordinal)) continue;
                    if (result[j]>=0) return null;
                    result[j]=i;
                }
            }
            return Array.IndexOf(result,-1)<0 ? result : null;
        }
        public bool CanExport { get { return MatchedCount == Roles.Length && VertexCount <= 160000 &&
            TriangleCount <= 200000 && parts.Count <= 128; } }
        static void WritePoint(BinaryWriter w, Point3D p) {
            w.Write((float)p.X); w.Write((float)p.Y); w.Write((float)p.Z);
        }
        static void VerifyRig(string file) {
            using (var r = new BinaryReader(File.OpenRead(file))) {
                string id=Encoding.ASCII.GetString(r.ReadBytes(8));
                Check(id==RigHeader || id==HandHeader, "Unrecognized character data.");
            }
        }
        public static void DisableRig(string file) {
            if (File.Exists(file)) { VerifyRig(file); File.Delete(file); }
        }
        void WriteTexture(BinaryWriter w, ImageBrush brush, ref long bytes) {
            if (brush==null) { w.Write(0); w.Write(0); return; }
            var img=new FormatConvertedBitmap((BitmapSource)brush.ImageSource,PixelFormats.Bgra32,null,0);
            int stride=img.PixelWidth*4;
            bytes+=stride*img.PixelHeight;
            Check(bytes<=224L*MiB, "Too much material data.");
            var pixels=new byte[stride*img.PixelHeight];
            img.CopyPixels(pixels,stride,0);
            w.Write(img.PixelWidth); w.Write(img.PixelHeight); w.Write(pixels);
        }
        ImageBrush ExtraMap(Map material, string key) {
            if(!material.ContainsKey(key)) return null;
            var slot=Obj(material[key]);
            if (Int(slot,"texCoord",0)!=0) return null;
            return Texture(Int(slot,"index"),512);
        }
        static float Factor(Map m,string name,float fallback) {
            double value=m.ContainsKey(name) ? Finite(Convert.ToDouble(m[name],CultureInfo.InvariantCulture)) : fallback;
            return (float)Math.Max(0,Math.Min(1,value));
        }
        void WriteRig(BinaryWriter w,bool live) {
            var rest = new Matrix3D[nodes.Length];
            var role = new int[nodes.Length];
            int[][] hands=live ? new[]{HandJoints("L"),HandJoints("R")} : new int[2][];
            int mask=(hands[0]!=null ? 1 : 0) | (hands[1]!=null ? 2 : 0);
            var fingers=new Dictionary<int,int>();
            for(int side=0;side<2;side++) if(hands[side]!=null)
                for(int j=0;j<Digits.Length;j++) fingers.Add(hands[side][j],Roles.Length+side*Digits.Length+j);
            foreach (int i in order) {
                rest[i] = parents[i]<0 ? local[i] : local[i]*rest[parents[i]];
                role[i] = parents[i]<0 ? -1 : role[parents[i]];
                for (int j=0; j<Roles.Length; ++j) {
                    int node;
                    if(body.TryGetValue(Roles[j],out node) && node==i) role[i]=j;
                }
                int finger;
                if (fingers.TryGetValue(i,out finger)) role[i]=finger;
            }
            w.Write(Encoding.ASCII.GetBytes(mask==0 ? RigHeader : HandHeader));
            foreach (string key in Roles)
                WritePoint(w,body.ContainsKey(key) ? rest[body[key]].Transform(new Point3D()) : new Point3D());
            if(mask!=0) {
                w.Write(mask);
                foreach(var hand in hands) if(hand!=null)
                    foreach(int node in hand) WritePoint(w,rest[node].Transform(new Point3D()));
            }
            w.Write(parts.Count);
            long bytes=0;
            for (int n=0; n<parts.Count; ++n) {
                Part p=parts[n];
                var mesh=(MeshGeometry3D)((GeometryModel3D)Rest.Children[n]).Geometry;
                var mat=(DiffuseMaterial)p.Material;
                var brush=mat.Brush as ImageBrush;
                var color=brush==null ? ((SolidColorBrush)mat.Brush).Color : mat.Color;
                var pbr=p.Info.ContainsKey("pbrMetallicRoughness") ? Obj(p.Info["pbrMetallicRoughness"]) : new Map();
                var ext=p.Info.ContainsKey("extensions") ? Obj(p.Info["extensions"]) : new Map();
                w.Write(p.Points.Length); w.Write(p.Indices.Count);
                w.Write(p.Blend ? (ext.ContainsKey("KHR_materials_anisotropy") ? 3 : 2) : p.Mask ? 1 : 0);
                w.Write(color.R); w.Write(color.G); w.Write(color.B); w.Write(color.A);
                w.Write(Factor(pbr,"roughnessFactor",1)); w.Write(Factor(pbr,"metallicFactor",1));
                w.Write(Factor(p.Info,"alphaCutoff",0.5f));
                WriteTexture(w,brush,ref bytes);
                WriteTexture(w,ExtraMap(p.Info,"normalTexture"),ref bytes);
                WriteTexture(w,ExtraMap(pbr,"metallicRoughnessTexture"),ref bytes);
                var ids = new byte[8];
                var weights = new byte[8];
                for (int i=0; i<p.Points.Length; ++i) {
                    WritePoint(w,mesh.Positions[i]);
                    Vector3D normal=p.Normals==null ? new Vector3D() : mesh.Normals[i];
                    w.Write((float)normal.X); w.Write((float)normal.Y); w.Write((float)normal.Z);
                    Point uv=p.UV==null ? new Point() : p.UV[i];
                    w.Write((float)uv.X); w.Write((float)uv.Y);
                    if (p.Skin==null) {
                        Check(!live || role[p.Node]>=0,"Rigid mesh has no body joint parent.");
                        ids[0]=(byte)Math.Max(0,role[p.Node]); weights[0]=255;
                    } else {
                        double total=0;
                        int written=0;
                        for (int j=0; j<p.Influences; ++j) {
                            int at=i*p.Influences+j;
                            total+=p.Weight[at];
                            int next=(int)Math.Round(total*255);
                            int joint=role[p.Skin.Joints[p.Joint[at]]];
                            Check(!live || next==written || joint>=0,"Weighted joint has no body parent.");
                            ids[j]=(byte)Math.Max(0,joint);
                            weights[j]=(byte)(next-written);
                            written=next;
                        }
                    }
                    w.Write(ids); w.Write(weights);
                }
                foreach (int index in p.Indices) w.Write(index);
            }
        }
        public void ExportRig(string file) {
            Check(CanExport, "This rig cannot be used in game.");
            string dir = Path.GetDirectoryName(file);
            Directory.CreateDirectory(dir);
            string temp = Path.Combine(dir,Path.GetRandomFileName());
            bool created = false;
            try {
                using (var stream = new FileStream(temp,FileMode.CreateNew,FileAccess.Write,FileShare.None))
                using (var w = new BinaryWriter(stream)) {
                    created = true;
                    WriteRig(w,true);
                }
                if (File.Exists(file)) {
                    VerifyRig(file);
                    File.Replace(temp,file,null);
                } else File.Move(temp,file);
            } finally { if (created && File.Exists(temp)) File.Delete(temp); }
        }

        // Bind only the optional renderer shipped beside the launcher. Never
        // search beside the input GLB or allow a model to supply a library path.
        [DllImport("kernel32.dll",CharSet=CharSet.Unicode)]
        static extern IntPtr LoadLibraryEx(string path,IntPtr file,int flags);
        [DllImport("kernel32.dll",CharSet=CharSet.Ansi,ExactSpelling=true)]
        static extern IntPtr GetProcAddress(IntPtr lib,string symbol);
        [StructLayout(LayoutKind.Sequential)]
        struct Vec { public float X,Y,Z; }
        delegate IntPtr OpenStudio(byte[] bytes,int size);
        delegate void CloseStudio(IntPtr context);
        delegate int RenderStudio(IntPtr context,float[] points,int count,Vec centre,
            float angle,float span,float viewHeight,int width,int height,[Out] byte[] pixels);
        static IntPtr module;
        static OpenStudio create;
        static CloseStudio close;
        static RenderStudio render;
        IntPtr studio;
        float[] coords;
        byte[] output;
        WriteableBitmap surface;
        public bool StartStudio(string path) {
            if (parts.Count>128 || VertexCount>160000 || TriangleCount>200000) return false;
            if (module==IntPtr.Zero) {
                if (!File.Exists(path)) return false;
                module=LoadLibraryEx(path,IntPtr.Zero,0x800);
                if(module==IntPtr.Zero) return false;
                create=(OpenStudio)Marshal.GetDelegateForFunctionPointer(GetProcAddress(module,"studio_open"),typeof(OpenStudio));
                close=(CloseStudio)Marshal.GetDelegateForFunctionPointer(GetProcAddress(module,"studio_close"),typeof(CloseStudio));
                render=(RenderStudio)Marshal.GetDelegateForFunctionPointer(GetProcAddress(module,"studio_frame"),typeof(RenderStudio));
            }
            if (render==null) return false;
            using(var bytes=new MemoryStream())
            using(var writer=new BinaryWriter(bytes)) {
                WriteRig(writer,false);
                studio=create(bytes.GetBuffer(),(int)bytes.Length);
            }
            if(studio==IntPtr.Zero) return false;
            coords=new float[VertexCount*6];
            return true;
        }
        public void StopStudio() {
            if (studio!=IntPtr.Zero) { close(studio); studio=IntPtr.Zero; }
            surface=null; output=null; coords=null;
        }
        public BitmapSource StudioFrame(Model3DGroup group,int w,int h,double angle,double zoom) {
            if(studio==IntPtr.Zero || w<1 || h<1) return null;
            if(surface==null || w!=surface.PixelWidth || h!=surface.PixelHeight) {
                surface=new WriteableBitmap(w,h,96,96,PixelFormats.Pbgra32,null);
                output=new byte[4*w*h];
            }
            int next=0;
            foreach(GeometryModel3D obj in group.Children) {
                var m=(MeshGeometry3D)obj.Geometry;
                var points=m.Positions;
                var normals=m.Normals;
                for(int i=0;i<points.Count;i++) {
                    var p=points[i];
                    var n=normals.Count==0 ? new Vector3D() : normals[i];
                    coords[next++]=(float)p.X; coords[next++]=(float)p.Y; coords[next++]=(float)p.Z;
                    coords[next++]=(float)n.X; coords[next++]=(float)n.Y; coords[next++]=(float)n.Z;
                }
            }
            var centre=new Vec { X=(float)Center.X, Y=(float)Center.Y, Z=(float)Center.Z };
            double extent=1.09*Math.Max(Height,Math.Max(Rest.Bounds.SizeX,Rest.Bounds.SizeZ)*h/w)/zoom;
            if (zoom>1) centre.Y+=(float)Math.Min(0.35*Height,0.46*Height*(1-1/zoom));
            Check(render(studio,coords,VertexCount,centre,(float)angle,(float)Span,(float)extent,w,h,output)!=0,
                  "Studio rendering unavailable.");
            surface.WritePixels(new Int32Rect(0,0,w,h),output,4*w,0);
            return surface;
        }

        static void VerifySaved(string file) {
            using (var reader = new BinaryReader(File.OpenRead(file))) ReadHeader(reader);
        }
        public static void Reset(string file) {
            if (!File.Exists(file)) return;
            VerifySaved(file);
            File.Delete(file);
        }
        // Store the exact bytes that passed validation. A private header and extension
        // keep ordinary GLBs out of the set of files we can replace or remove.
        public void Save(string file) {
            string dir = Path.GetDirectoryName(file);
            Directory.CreateDirectory(dir);
            string temp = Path.Combine(dir,Path.GetRandomFileName());
            byte[] name = Encoding.UTF8.GetBytes(Name);
            Check(name.Length > 0 && name.Length <= 1024, "Model name too long.");
            bool created = false;
            try {
                using (var stream = new FileStream(temp,FileMode.CreateNew,FileAccess.Write,FileShare.None))
                using (var writer = new BinaryWriter(stream)) {
                    created = true;
                    writer.Write(Encoding.ASCII.GetBytes(Signature));
                    writer.Write((ushort)name.Length);
                    writer.Write(name);
                    writer.Write(data);
                }
                if (File.Exists(file)) {
                    VerifySaved(file);
                    File.Replace(temp,file,null);
                } else File.Move(temp,file);
            } finally { if (created && File.Exists(temp)) File.Delete(temp); }
        }
    }
}
'@
}
