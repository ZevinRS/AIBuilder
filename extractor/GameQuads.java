import com.google.gson.*;
import com.mojang.blaze3d.platform.NativeImage;
import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import net.minecraft.SharedConstants;
import net.minecraft.client.renderer.block.dispatch.*;
import net.minecraft.client.renderer.texture.*;
import net.minecraft.client.resources.ClientPackSource;
import net.minecraft.client.resources.metadata.animation.*;
import net.minecraft.client.resources.model.*;
import net.minecraft.client.resources.model.geometry.BakedQuad;
import net.minecraft.client.resources.model.sprite.*;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.*;
import net.minecraft.server.packs.resources.*;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

/**
 * Test tool: has the game bake every block state, for comparison with our own baker.
 * See extractor/README.md.
 */
public class GameQuads {
    static class FakeSprite extends TextureAtlasSprite {
        FakeSprite(SpriteContents c) { super(TextureAtlas.LOCATION_BLOCKS, c, c.width(), c.height(), 0, 0, 0); }
    }

    static ResourceManager resources;

    static TextureAtlasSprite sprite(Identifier id) {
        try {
            Resource r = resources.getResourceOrThrow(id.withPath(p -> "textures/" + p + ".png"));
            NativeImage img;
            try (InputStream in = r.open()) { img = NativeImage.read(in); }
            var anim = r.metadata().getSection(AnimationMetadataSection.TYPE);
            FrameSize size = anim.map(a -> a.calculateFrameSize(img.getWidth(), img.getHeight())).orElse(new FrameSize(img.getWidth(), img.getHeight()));
            return new FakeSprite(new SpriteContents(id, size, img, anim, List.of(), Optional.empty()));
        } catch (IOException e) { throw new UncheckedIOException(e); }
    }

    static Method method(Class<?> c, String name) {
        for (Method m : c.getDeclaredMethods()) if (m.getName().equals(name)) { m.setAccessible(true); return m; }
        throw new NoSuchElementException(name);
    }

    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        ExecutorService ex = Executors.newFixedThreadPool(4);
        Path empty = Files.createTempDirectory("gamequads");
        PackResources vanilla = ((VanillaPackResources) method(ClientPackSource.class, "createVanillaPackSource").invoke(null, empty)).fullResources();
        resources = new MultiPackResourceManager(PackType.CLIENT_RESOURCES, List.of(vanilla));

        var models = ((CompletableFuture<Map<Identifier, UnbakedModel>>) method(ModelManager.class, "loadBlockModels").invoke(null, resources, ex)).get();
        var states = BlockStateModelLoader.loadBlockStates(resources, ex).get();
        Object resolved = method(ModelManager.class, "discoverModelDependencies").invoke(null, models, states, new ClientItemInfoLoader.LoadedClientInfos(Map.of()));
        var missing = (ResolvedModel) method(resolved.getClass(), "missing").invoke(resolved);
        var all = (Map<Identifier, ResolvedModel>) method(resolved.getClass(), "models").invoke(resolved);
        Map<Identifier, TextureAtlasSprite> sprites = new ConcurrentHashMap<>();
        // An atlas that loads each texture when it is first asked for.
        Map<Identifier, TextureAtlasSprite> onDemand = new HashMap<>() {
            @Override public TextureAtlasSprite get(Object id) { return sprites.computeIfAbsent((Identifier) id, GameQuads::sprite); }
            @Override public TextureAtlasSprite getOrDefault(Object id, TextureAtlasSprite other) { return get(id); }
            @Override public boolean containsKey(Object id) { return true; }
        };
        var atlas = new SpriteLoader.Preparations(16, 16, 0, sprite(Identifier.withDefaultNamespace("block/stone")), onDemand, CompletableFuture.completedFuture(null));
        MaterialBaker materials = new MaterialBaker(atlas, atlas);
        var baked = new ModelBakery(null, null, null, states.models(), Map.of(), all, missing).bakeModels(materials, ex).get();

        JsonArray quads = new JsonArray(), out = new JsonArray();
        Map<JsonElement, Integer> index = new HashMap<>();
        for (Block b : BuiltInRegistries.BLOCK) for (BlockState s : b.getStateDefinition().getPossibleStates()) {
            BlockStateModel m = baked.getBlockStateModel(s);
            Set<Integer> seen = new TreeSet<>();
            boolean ao = true;
            for (int seed = 0; seed < 24; seed++) { // enough draws to see each random alternative
                List<BlockStateModelPart> parts = new ArrayList<>();
                m.collectParts(RandomSource.create(seed * 7919L), parts);
                for (BlockStateModelPart p : parts) {
                    ao &= p.useAmbientOcclusion();
                    for (int d = -1; d < 6; d++) for (BakedQuad q : p.getQuads(d < 0 ? null : Direction.values()[d])) {
                        JsonElement e = quad(q, d);
                        seen.add(index.computeIfAbsent(e, k -> { quads.add(k); return quads.size() - 1; }));
                    }
                }
            }
            JsonArray a = new JsonArray();
            a.add(ao ? 1 : 0);
            seen.forEach(a::add);
            out.add(a);
        }
        JsonObject root = new JsonObject();
        root.add("quads", quads);
        root.add("states", out);
        try (Writer w = Files.newBufferedWriter(Path.of(args[0]), StandardCharsets.UTF_8)) { new Gson().toJson(root, w); }
        System.err.println("gamequads: " + quads.size() + " quads, " + out.size() + " states");
        System.exit(0);
    }

    /** [12 positions, 8 uvs, sprite, direction, cull, tint, shade, emission, layer] */
    static JsonElement quad(BakedQuad q, int cull) {
        JsonArray a = new JsonArray();
        for (int i = 0; i < 4; i++) { a.add(q.position(i).x()); a.add(q.position(i).y()); a.add(q.position(i).z()); }
        for (int i = 0; i < 4; i++) {
            long uv = q.packedUV(i);
            a.add(net.minecraft.client.model.geom.builders.UVPair.unpackU(uv));
            a.add(net.minecraft.client.model.geom.builders.UVPair.unpackV(uv));
        }
        var m = q.materialInfo();
        a.add(m.sprite().contents().name().toString());
        a.add(q.direction().ordinal());
        a.add(cull);
        a.add(m.tintIndex());
        a.add(m.shadeDirectionOverride() == null ? -1 : m.shadeDirectionOverride().ordinal());
        a.add(m.lightEmission());
        a.add(m.layer().name());
        return a;
    }
}
