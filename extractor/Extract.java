import com.google.gson.*;
import com.mojang.math.Transformation;
import com.mojang.serialization.JsonOps;
import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.client.color.block.*;
import net.minecraft.client.model.geom.*;
import net.minecraft.client.model.geom.builders.LayerDefinition;
import net.minecraft.client.renderer.BiomeColors;
import net.minecraft.client.renderer.block.*;
import net.minecraft.client.renderer.block.model.*;
import net.minecraft.client.renderer.special.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.shapes.VoxelShape;

/** Exports data that exists only in game code. Usage: java -cp (game jar + libraries) Extract.java OUT_DIR */
public class Extract {
    static final Gson GSON = new GsonBuilder().disableHtmlEscaping().create();
    static final Direction[] DIRS = Direction.values(); // down, up, north, south, west, east

    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        Files.createDirectories(out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        net.minecraft.client.core.registries.BuiltInClientRegistries.bootStrap();
        write(out.resolve("blocks.json"), blocks());
        write(out.resolve("layers.json"), layers());
        System.err.println("extract: done");
        System.exit(0);
    }

    static void write(Path p, JsonElement e) throws IOException {
        try (Writer w = Files.newBufferedWriter(p, StandardCharsets.UTF_8)) { GSON.toJson(e, w); }
        System.err.println("extract: " + p.getFileName() + " " + Files.size(p) / 1024 + " KiB");
    }

    // ---- blocks -------------------------------------------------------------------------------

    static JsonObject blocks() {
        BlockColors colors = BlockColors.createDefault();
        Map<BlockState, BlockModel.Unbaked> special = BuiltInBlockModels.createBlockModels(colors);
        JsonArray blocks = new JsonArray();
        Dedupe masks = new Dedupe();
        Dedupe models = new Dedupe();
        for (Block block : BuiltInRegistries.BLOCK) {
            JsonObject b = new JsonObject();
            b.addProperty("id", BuiltInRegistries.BLOCK.getKey(block).toString());
            JsonArray classes = new JsonArray();
            for (Class<?> c = block.getClass(); c != Block.class && c != null; c = c.getSuperclass()) classes.add(c.getSimpleName());
            b.add("classes", classes);
            JsonObject props = new JsonObject();
            for (Property<?> p : block.getStateDefinition().getProperties()) {
                JsonArray vals = new JsonArray();
                for (Object v : p.getPossibleValues()) vals.add(valueName(p, v));
                props.add(p.getName(), vals);
            }
            b.add("props", props);
            if (block.defaultBlockState().hasBlockEntity()) {
                try {
                    var be = ((EntityBlock) block).newBlockEntity(BlockPos.ZERO, block.defaultBlockState());
                    if (be != null) b.addProperty("block_entity", BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(be.getType()).toString());
                } catch (Throwable t) { System.err.println("extract: no block entity for " + b.get("id") + ": " + t); }
            }
            JsonArray states = new JsonArray();
            int i = 0;
            for (BlockState s : block.getStateDefinition().getPossibleStates()) {
                if (s == block.defaultBlockState()) b.addProperty("default", i);
                states.add(state(s, colors, special.get(s), masks, models));
                i++;
            }
            b.add("states", states);
            blocks.add(b);
        }
        JsonObject root = new JsonObject();
        root.addProperty("format", 2);
        root.addProperty("version", SharedConstants.getCurrentVersion().id());
        root.addProperty("data_version", SharedConstants.getCurrentVersion().dataVersion().version());
        root.add("face_masks", masks.list);
        root.add("special_models", models.list);
        root.add("blocks", blocks);
        return root;
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    static String valueName(Property p, Object v) { return p.getName((Comparable) v); }

    static JsonObject state(BlockState s, BlockColors colors, BlockModel.Unbaked special, Dedupe masks, Dedupe models) {
        BlockGetter g = EmptyBlockGetter.INSTANCE;
        JsonObject o = new JsonObject();
        JsonObject p = new JsonObject();
        for (Property<?> k : s.getProperties()) p.addProperty(k.getName(), valueName(k, s.getValue(k)));
        o.add("p", p);
        if (s.isAir()) o.addProperty("air", true);
        if (s.getRenderShape() == RenderShape.INVISIBLE) o.addProperty("invisible", true);
        if (s.getLightEmission() != 0) o.addProperty("light", s.getLightEmission());
        o.addProperty("damp", s.getLightDampening());
        if (s.propagatesSkylightDown()) o.addProperty("sky", true);
        if (s.useShapeForLightOcclusion()) o.addProperty("shape_light", true);
        if (s.canOcclude()) o.addProperty("occ", true);
        if (s.isSolidRender()) o.addProperty("solid", true);
        if (!s.isLightPermeable()) o.addProperty("view_block", true);
        if (s.isCollisionShapeFullBlock(g, BlockPos.ZERO)) o.addProperty("full", true);
        if (s.emissiveRendering()) o.addProperty("emissive", true);
        if (s.isSolid()) o.addProperty("solid_material", true);
        if (s.isSolid() && s.getBlock() != Blocks.COBWEB && s.getBlock() != Blocks.BAMBOO_SAPLING) o.addProperty("blocks_motion", true);
        if (s.getBlock() instanceof HalfTransparentBlock || s.getBlock() instanceof LeavesBlock) o.addProperty("fluid_overlay", true);
        if (s.canBeReplaced()) o.addProperty("replaceable", true);
        o.addProperty("ao", s.getShadeBrightness(g, BlockPos.ZERO));
        if (s.hasOffsetFunction()) {
            // Sampled so the offset kind (XZ or XYZ) and range can be recovered.
            boolean y = false; double max = 0;
            for (int i = 0; i < 64; i++) {
                var v = s.getOffset(new BlockPos(i * 7, 0, i * 13));
                if (v.y != 0) y = true;
                max = Math.max(max, Math.max(Math.abs(v.x), Math.abs(v.z)));
            }
            o.addProperty("offset", y ? "xyz" : "xz");
            o.addProperty("offset_max", max);
        }
        int skip = 0, sturdy = 0;
        JsonArray occ = new JsonArray();
        for (Direction d : DIRS) {
            if (s.skipRendering(s, d)) skip |= 1 << d.ordinal();
            if (s.isFaceSturdy(g, BlockPos.ZERO, d)) sturdy |= 1 << d.ordinal();
            occ.add(masks.add(new JsonPrimitive(faceMask(s.getFaceOcclusionShape(d), d))));
        }
        o.addProperty("skip", skip);
        o.addProperty("sturdy", sturdy);
        o.add("faces", occ);
        FluidState f = s.getFluidState();
        if (!f.isEmpty()) {
            JsonObject fo = new JsonObject();
            fo.addProperty("id", BuiltInRegistries.FLUID.getKey(f.getType()).toString());
            fo.addProperty("amount", f.getAmount());
            fo.addProperty("source", f.isSource());
            fo.addProperty("falling", f.isFalling());
            o.add("fluid", fo);
        }
        JsonArray tints = new JsonArray();
        for (BlockTintSource t : colors.getTintSources(s)) tints.add(tint(t, s));
        if (!tints.isEmpty()) o.add("tints", tints);
        if (special != null) {
            JsonElement m = model(special);
            if (m != null) o.addProperty("special", models.add(m));
        }
        return o;
    }

    /** Occlusion shape of one face as a 16x16 grid, 64 hex digits, row-major over the face's two axes. */
    static String faceMask(VoxelShape shape, Direction d) {
        if (shape.isEmpty()) return "0";
        boolean[] cells = new boolean[256];
        for (AABB b : shape.toAabbs()) {
            double a0, a1, b0, b1;
            switch (d.getAxis()) {
                case X -> { a0 = b.minZ; a1 = b.maxZ; b0 = b.minY; b1 = b.maxY; }
                case Y -> { a0 = b.minX; a1 = b.maxX; b0 = b.minZ; b1 = b.maxZ; }
                default -> { a0 = b.minX; a1 = b.maxX; b0 = b.minY; b1 = b.maxY; }
            }
            for (int v = 0; v < 16; v++) for (int u = 0; u < 16; u++) {
                double cu = (u + .5) / 16, cv = (v + .5) / 16;
                if (cu > a0 && cu < a1 && cv > b0 && cv < b1) cells[v * 16 + u] = true;
            }
        }
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < 256; i += 4) {
            int n = 0;
            for (int j = 0; j < 4; j++) if (cells[i + j]) n |= 1 << j;
            sb.append(Character.forDigit(n, 16));
        }
        return sb.toString();
    }

    // Distinct sentinel per biome colour resolver, so a tint source reveals which one it asks for.
    static final Map<ColorResolver, String> RESOLVERS = Map.of(
        BiomeColors.GRASS_COLOR_RESOLVER, "grass", BiomeColors.FOLIAGE_COLOR_RESOLVER, "foliage",
        BiomeColors.DRY_FOLIAGE_COLOR_RESOLVER, "dry_foliage", BiomeColors.WATER_COLOR_RESOLVER, "water");
    static String asked;
    static final BlockAndTintGetter PROBE = (BlockAndTintGetter) Proxy.newProxyInstance(
        Extract.class.getClassLoader(), new Class<?>[]{BlockAndTintGetter.class}, (proxy, m, a) -> {
            if (m.getName().equals("getBlockTint")) { asked = RESOLVERS.getOrDefault(a[1], "unknown"); return -1; }
            if (m.isDefault()) return InvocationHandler.invokeDefault(proxy, m, a);
            return m.invoke(BlockAndTintGetter.EMPTY, a);
        });

    static JsonElement tint(BlockTintSource t, BlockState s) {
        asked = null;
        int c = t.colorInWorld(s, PROBE, BlockPos.ZERO);
        return asked != null ? new JsonPrimitive(asked) : new JsonPrimitive(c & 0xffffff);
    }

    // ---- special block models -----------------------------------------------------------------

    /** Null when the model is just the ordinary block-state model. */
    static JsonElement model(BlockModel.Unbaked m) {
        JsonObject o = new JsonObject();
        switch (m) {
            case SpecialBlockModelWrapper.Unbaked<?> w -> {
                o = SpecialModelRenderers.CODEC.encodeStart(JsonOps.INSTANCE, w.model()).getOrThrow().getAsJsonObject().deepCopy();
                matrix(o, w.transformation());
            }
            case CompositeBlockModel.Unbaked c -> {
                JsonElement custom = model(c.custom());
                if (custom == null) return null;
                o.addProperty("type", "composite");
                o.add("custom", custom);
                matrix(o, c.transformation());
            }
            case ConditionalBlockModel.Unbaked c -> { // only IsXmas; the everyday look is the false branch
                return model(c.onFalse());
            }
            case BlockStateModelWrapper.Unbaked w -> { return null; }
            case SelectBlockModel.Unbaked s -> { // varies by display context only
                return s.fallback().map(Extract::model).orElse(null);
            }
            default -> {
                if (m.getClass().getSimpleName().isEmpty() || m.getClass().getName().contains("EmptyBlockModel")) return null;
                o.addProperty("type", "unhandled:" + m.getClass().getName());
            }
        }
        return o;
    }

    static void matrix(JsonObject o, Optional<Transformation> t) {
        if (t.isEmpty()) return;
        JsonArray a = new JsonArray(); // column-major
        for (float f : t.get().getMatrix().get(new float[16])) a.add(f);
        o.add("matrix", a);
    }

    // ---- entity-style geometry ----------------------------------------------------------------

    static JsonObject layers() {
        JsonObject o = new JsonObject();
        for (var e : new TreeMap<>(stringKeys(LayerDefinitions.createRoots())).entrySet()) o.add(e.getKey(), part(e.getValue().bakeRoot()));
        return o;
    }

    static Map<String, LayerDefinition> stringKeys(Map<ModelLayerLocation, LayerDefinition> m) {
        Map<String, LayerDefinition> r = new HashMap<>();
        m.forEach((k, v) -> r.put(k.model().getPath() + "#" + k.layer(), v));
        return r;
    }

    @SuppressWarnings("unchecked")
    static JsonObject part(ModelPart p) {
        try {
            JsonObject o = new JsonObject();
            PartPose q = p.getInitialPose();
            float[] pose = {q.x(), q.y(), q.z(), q.xRot(), q.yRot(), q.zRot(), q.xScale(), q.yScale(), q.zScale()};
            if (!q.equals(PartPose.ZERO)) o.add("pose", floats(pose));
            JsonArray quads = new JsonArray();
            for (ModelPart.Cube c : (List<ModelPart.Cube>) field("cubes").get(p)) for (ModelPart.Polygon poly : c.polygons) {
                JsonArray v = new JsonArray();
                for (ModelPart.Vertex x : poly.vertices()) for (float f : new float[]{x.x(), x.y(), x.z(), x.u(), x.v()}) v.add(Float.isFinite(f) ? f : 0f); // some untextured layers divide by zero
                quads.add(v);
            }
            if (!quads.isEmpty()) o.add("quads", quads);
            JsonObject kids = new JsonObject();
            for (var e : new TreeMap<>((Map<String, ModelPart>) field("children").get(p)).entrySet()) kids.add(e.getKey(), part(e.getValue()));
            if (kids.size() > 0) o.add("children", kids);
            return o;
        } catch (ReflectiveOperationException e) { throw new RuntimeException(e); }
    }

    static Field field(String n) throws ReflectiveOperationException {
        Field f = ModelPart.class.getDeclaredField(n);
        f.setAccessible(true);
        return f;
    }

    static JsonArray floats(float[] a) { JsonArray r = new JsonArray(); for (float f : a) r.add(f); return r; }

    static class Dedupe {
        final JsonArray list = new JsonArray();
        final Map<JsonElement, Integer> index = new HashMap<>();
        int add(JsonElement e) { return index.computeIfAbsent(e, k -> { list.add(k); return list.size() - 1; }); }
    }
}
