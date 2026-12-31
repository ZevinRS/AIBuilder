-- Ready-made parts for build scripts, written with the same functions scripts use.
-- Read fresh for every build, so edits apply at once. Describe changes to the options in guide.md.

local floor, ceil, abs, min, max, sin, cos, pi, sqrt = math.floor, math.ceil, math.abs, math.min, math.max, math.sin, math.cos, math.pi, math.sqrt
local OPPOSITE = { north = "south", south = "north", east = "west", west = "east" }
local REQUIRED = {}

local function fail(message)
	error(message, 0)
end

-- Fills in defaults, and names any option that is missing or misspelled.
local function options(name, given, known)
	if type(given) ~= "table" then
		fail(name .. " takes a table, such as " .. name .. "{x=0, ...}")
	end
	local out = {}
	for key, default in known do
		if given[key] == true and default == "" then
			-- "Yes, with the usual settings" for something that is worked out when left out.
		elseif given[key] ~= nil then
			if type(default) == "number" and type(given[key]) == "boolean" then
				fail(name .. " " .. key .. " is a number, such as " .. default)
			end
			out[key] = given[key]
		elseif default == REQUIRED then
			fail(name .. " needs " .. key)
		elseif default ~= "" then
			out[key] = default
		end
	end
	for key in given do
		if known[key] == nil then
			local names = {}
			for k in known do
				table.insert(names, k)
			end
			table.sort(names)
			fail(name .. " has no option \"" .. tostring(key) .. "\"; it takes " .. table.concat(names, ", "))
		end
	end
	return out
end

local function box(o)
	o.x1, o.x2 = min(o.x1, o.x2), max(o.x1, o.x2)
	o.z1, o.z2 = min(o.z1, o.z2), max(o.z1, o.z2)
end

-- A material's full block, stairs, slab and trapdoor, from any one of their names.
local families = {}
local function family(name)
	if families[name] then
		return families[name]
	end
	local base = name
	for _, ending in { "_stairs", "_slab", "_planks" } do
		if string.sub(base, -#ending) == ending then
			base = string.sub(base, 1, -#ending - 1)
			break
		end
	end
	if not exists(base .. "_stairs") and exists(string.sub(base, 1, -2) .. "_stairs") then
		base = string.sub(base, 1, -2)
	end
	local f = {}
	for _, full in { name, base .. "_planks", base .. "s", base } do
		if exists(full) and not string.find(full, "_stairs$") and not string.find(full, "_slab$") then
			f.full = full
			break
		end
	end
	if not f.full then
		fail("unknown block or material \"" .. name .. "\"")
	end
	f.stairs = exists(base .. "_stairs") and base .. "_stairs" or nil
	f.slab = exists(base .. "_slab") and base .. "_slab" or nil
	f.trapdoor = exists(base .. "_trapdoor") and base .. "_trapdoor" or nil
	families[name] = f
	return f
end

-- A material is a name, a list of names, or names with weights. Returns a function giving the family at a block.
local function material(m)
	if type(m) == "string" and string.find(m, ",") then
		-- Weights as in block mixes: "3 stone, 1 andesite" or "60% stone, 40% andesite".
		local list = {}
		for part in string.gmatch(m, "[^,]+") do
			local weight, name = string.match(part, "^%s*([%d%.]+)%%?%s+(%S+)%s*$")
			name = name or string.match(part, "^%s*(%S+)%s*$") or fail("cannot read \"" .. part .. "\" in a list of materials")
			list[name] = (list[name] or 0) + (tonumber(weight) or 1)
		end
		m = list
	end
	if type(m) == "string" then
		local f = family(m)
		return function()
			return f
		end
	end
	if type(m) ~= "table" then
		fail("expected a material name such as \"dark_oak\", or a list of them")
	end
	local items, total = {}, 0
	for k, v in m do
		local name, weight = k, v
		if type(k) == "number" then
			name, weight = v, 1
		end
		total += weight
		table.insert(items, { family(name), weight, name })
	end
	if #items == 0 then
		fail("a material list is empty")
	end
	table.sort(items, function(a, b)
		return a[3] < b[3]
	end)
	return function(x, y, z)
		local pick = rand(x, y, z, 77) * total
		for _, item in items do
			pick -= item[2]
			if pick <= 0 then
				return item[1]
			end
		end
		return items[#items][1]
	end
end

local function half(v)
	return floor(v * 2 + 0.5) / 2
end

-- Covers an area with a sloped skin of full blocks, stairs and slabs.
-- `height(x, z)` gives the y of the top block (a half means a slab on top), or nil for no block.
-- `pick(x, z)` gives the material function of a column.
local function skin(x1, z1, x2, z2, height, pick, thickness)
	local tops = {}
	for x = x1 - 1, x2 + 1 do
		local row = {}
		tops[x] = row
		if x >= x1 and x <= x2 then
			for z = z1, z2 do
				local h = height(x, z)
				if h then
					row[z] = half(h) + 1
				end
			end
		end
	end
	local sides = { { "east", 1, 0 }, { "west", -1, 0 }, { "south", 0, 1 }, { "north", 0, -1 } }
	for x = x1, x2 do
		for z = z1, z2 do
			local top = tops[x][z]
			if top then
				local mat = pick(x, z)
				local low, facing, rise = top, nil, 0
				for _, side in sides do
					local lower = tops[x + side[2]][z + side[3]]
					local upper = tops[x - side[2]][z - side[3]]
					if lower then
						low = min(low, lower)
					end
					-- Stairs face the higher side. An open edge only counts when the slope rises away from it.
					local drop = 0
					if lower and lower < top and upper and upper >= top then
						drop = top - lower + (upper - top) / 100
					elseif not lower and upper and upper > top then
						drop = 0.5
					elseif thickness < 1 and lower and lower < top and not upper then
						drop = 0.25
					end
					if drop > rise then
						facing, rise = OPPOSITE[side[1]], drop
					end
				end
				-- Stairs have an open side, so a higher neighbour there would leave a hole.
				if facing then
					for _, side in sides do
						local n = tops[x + side[2]][z + side[3]]
						if side[1] ~= facing and n and n > top then
							facing = nil
							break
						end
					end
				end
				local last = ceil(top) - 1
				for y = min(floor(low - thickness + 0.5), last), last do
					local f = mat(x, y, z)
					local block = f.full
					if y == last then
						if top % 1 ~= 0 then
							block = f.slab or f.full
						elseif facing and f.stairs then
							block = f.stairs .. "[facing=" .. facing .. "]"
						elseif thickness < 1 and f.slab and low >= last + 0.5 then
							block = f.slab .. "[type=top]"
						end
					end
					set(x, y, z, block)
				end
			end
		end
	end
	return tops
end

function surface(t)
	local o = options("surface", t, { x1 = REQUIRED, x2 = REQUIRED, z1 = REQUIRED, z2 = REQUIRED, height = REQUIRED, block = REQUIRED, thickness = 1 })
	box(o)
	local pick
	if type(o.block) == "function" then
		local known = {}
		pick = function(x, z)
			local name = o.block(x, z)
			known[name] = known[name] or material(name)
			return known[name]
		end
	else
		local m = material(o.block)
		pick = function()
			return m
		end
	end
	skin(floor(o.x1), floor(o.z1), ceil(o.x2), ceil(o.z2), o.height, pick, o.thickness)
end

-- How far up the roof is, from 0 at the eaves (u=0) to 1 at the ridge (u=1).
local PROFILES = {
	flare = function(u)
		return 0.45 * u + 0.55 * u ^ 1.9
	end,
	swell = function(u)
		return 0.3 * u + 0.7 * (0.5 - 0.5 * cos(pi * u))
	end,
	straight = function(u)
		return u
	end,
}

local function profile(name, what)
	return PROFILES[name] or fail(what .. " shape must be \"flare\", \"swell\" or \"straight\"")
end

function curved_roof(t)
	local o = options("curved_roof", t, {
		x1 = REQUIRED, x2 = REQUIRED, z1 = REQUIRED, z2 = REQUIRED, y = REQUIRED, block = REQUIRED,
		trim = "", gable = "", height = "", overhang = 2, ends = 1, ridge = "", ribs = 0, shape = "flare",
	})
	box(o)
	local curve = profile(o.shape, "curved_roof")
	local along_x = o.x2 - o.x1 >= o.z2 - o.z1
	if o.ridge then
		if o.ridge ~= "x" and o.ridge ~= "z" then
			fail("curved_roof ridge must be \"x\" or \"z\"")
		end
		along_x = o.ridge == "x"
	end
	-- a runs along the ridge, b across it.
	local a1, a2, b1, b2 = o.x1, o.x2, o.z1, o.z2
	if not along_x then
		a1, a2, b1, b2 = o.z1, o.z2, o.x1, o.x2
	end
	local mid, reach = (b1 + b2) / 2, (b2 - b1) / 2 + o.overhang
	local rise = o.height or reach * 1.3
	-- The skin passes just over the top of the walls.
	local base = o.y - rise * curve(max(o.overhang - 1, 0) / reach)
	local function slope(b)
		return base + rise * curve(1 - abs(b - mid) / reach)
	end
	local main = material(o.block)
	local trim = o.trim and material(o.trim)
	local lo, hi = a1 - o.ends, a2 + o.ends
	local function split(x, z)
		if along_x then
			return x, z
		end
		return z, x
	end
	local function framed(a, b)
		return trim and (a == lo or a == hi or abs(b - mid) < 1)
	end
	local function height(x, z)
		local a, b = split(x, z)
		local h = half(slope(b))
		if framed(a, b) then
			return h + (abs(b - mid) < 1 and 0.5 or 1)
		end
		if o.ribs > 1 and (a - lo) % o.ribs == 0 and abs(b - mid) < reach then
			return h - 1
		end
		return h
	end
	local c1, c2 = b1 - o.overhang, b2 + o.overhang
	local X1, Z1, X2, Z2 = lo, c1, hi, c2
	if not along_x then
		X1, Z1, X2, Z2 = c1, lo, c2, hi
	end
	-- The infill goes first, so the roof always wins where they meet.
	if o.gable then
		for b = b1, b2 do
			for _, a in { a1, a2 } do
				local top = floor(slope(b))
				if top > o.y then
					if along_x then
						fill(a, o.y + 1, b, a, top, b, o.gable)
					else
						fill(b, o.y + 1, a, b, top, a, o.gable)
					end
				end
			end
		end
	end
	skin(X1, Z1, X2, Z2, height, function(x, z)
		return framed(split(x, z)) and trim or main
	end, 1)
	return ceil(base + rise) + 1
end

-- A dormer standing out of a roof that is already there. It reads the roof, so it always meets it:
-- `x`, `z` is the middle of the front wall, which faces `facing`, and `y` its lowest row.
function dormer(t)
	local o = options("dormer", t, {
		x = REQUIRED, z = REQUIRED, y = REQUIRED, facing = REQUIRED, block = REQUIRED, wall = REQUIRED,
		width = 5, height = 3, window = "glass_pane", trim = "", depth = 24,
	})
	local step = ({ north = { 0, 1 }, south = { 0, -1 }, east = { -1, 0 }, west = { 1, 0 } })[o.facing]
	if not step then
		fail("dormer facing must be north, south, east or west")
	end
	if o.width < 3 or o.width % 2 == 0 then
		fail("dormer width must be an odd number of at least 3, so it has a middle")
	end
	local main, trim = material(o.block), material(o.trim or o.block)
	local wide = (o.width - 1) / 2
	local top = o.y + o.height + wide + 1
	-- a runs along the front, d into the roof.
	local function at_(a, d)
		return o.x + step[1] * d - step[2] * a, o.z + step[2] * d + step[1] * a
	end
	-- Side of the slope that is lower, so stairs climb towards the middle.
	local function towards(a)
		local dx, dz = -step[2], step[1]
		if a > 0 then
			dx, dz = -dx, -dz
		end
		return dx > 0 and "east" or dx < 0 and "west" or dz > 0 and "south" or "north"
	end
	local function crown(a)
		return o.y + o.height + wide - abs(a)
	end
	-- The surface of the main roof before anything changes, or nil where there is none.
	local surface = {}
	for a = -wide - 1, wide + 1 do
		surface[a] = {}
		for d = -1, o.depth do
			local x, z = at_(a, d)
			for y = top + 40, o.y - 4, -1 do
				if get(x, y, z) ~= "air" then
					surface[a][d] = y
					break
				end
			end
		end
	end
	-- How far each row runs before the main roof is as high as it is.
	local ends, longest = {}, 0
	for a = -wide - 1, wide + 1 do
		local d = 0
		while d <= o.depth and (surface[a][d] or -1e9) < crown(a) do
			d += 1
		end
		if d > o.depth then
			local ridge
			for i = 0, o.depth do
				ridge = max(ridge or -1e9, surface[a][i] or -1e9)
			end
			if ridge > o.y then
				fail("dormer is " .. crown(a) - ridge .. " taller than the roof behind it, which peaks at y=" .. ridge .. ". Make it lower or narrower, or lower y")
			end
			fail("dormer found no roof rising behind (" .. o.x .. ", " .. o.y .. ", " .. o.z .. "). Build the main roof first, and face the dormer down its slope")
		end
		if abs(a) <= wide and d == 0 then
			fail("dormer front is inside the roof, which is already at y=" .. surface[a][0] .. " there. Move it down the slope or raise y")
		end
		ends[a], longest = d, max(longest, d)
	end
	-- Open the main roof under the new one, so the room gets the space and the light.
	for a = -wide + 1, wide - 1 do
		for d = 1, ends[a] - 1 do
			local x, z = at_(a, d)
			local s = surface[a][d]
			if s and s >= o.y then
				fill(x, max(o.y, s - 2), z, x, s, z, "air")
			end
		end
	end
	-- Cheeks and front reach down to the main roof wherever it is.
	for a = -wide, wide do
		for d = 0, ends[a] - 1 do
			if d == 0 or abs(a) == wide then
				local x, z = at_(a, d)
				local s = surface[a][d]
				local from = min(o.y, (s or o.y) + 1)
				if d > 0 then
					from = (s or o.y - 1) + 1
				end
				-- The notch of a stair would let light in from the side.
				if s and s < crown(a) then
					set(x, s, z, main(x, s, z).full)
				end
				if crown(a) - 1 >= from then
					fill(x, from, z, x, crown(a) - 1, z, o.wall)
				end
			end
		end
	end
	if o.window then
		local side = max(wide - 1, 0)
		local x1, z1 = at_(-side, 0)
		local x2, z2 = at_(side, 0)
		fill(x1, o.y + 1, z1, x2, o.y + max(o.height - 1, 1), z2, o.window)
	end
	for a = -wide - 1, wide + 1 do
		for d = -1, ends[a] - 1 do
			local x, z = at_(a, d)
			local m = (d == -1 and trim or main)(x, crown(a), z)
			if a == 0 then
				set(x, crown(a), z, m.full)
			elseif d == ends[a] - 1 and abs(a) <= wide then
				set(x, crown(a), z, m.full)
			else
				set(x, crown(a), z, m.stairs and (m.stairs .. "[facing=" .. towards(a) .. "]") or m.full)
			end
			if a == 0 then
				set(x, crown(a) + 1, z, m.slab or m.full)
			end
		end
		-- Close what is left between the end of this row and a steep main roof.
		local x, z = at_(a, ends[a])
		local s = surface[a][ends[a]]
		if s and abs(a) <= wide then
			for y = crown(a), s do
				-- Full blocks stay as they are, such as a ridge in another material.
				local now = get(x, y, z)
				if now == "air" or string.find(now, "_stairs") or string.find(now, "_slab") then
					set(x, y, z, main(x, y, z).full)
				end
			end
		end
	end
	return crown(0) + 1
end

function spire(t)
	local o = options("spire", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, r = REQUIRED, block = REQUIRED,
		height = "", trim = "", sides = "round", shape = "flare", overhang = 1, finial = exists("waxed_lightning_rod") and "waxed_lightning_rod" or "lightning_rod",
	})
	local curve = profile(o.shape, "spire")
	local reach = o.r + o.overhang + 0.5
	local rise = o.height or o.r * 3
	local function distance(x, z)
		local a, b = abs(x - o.x), abs(z - o.z)
		if o.sides == "round" then
			return sqrt(a * a + b * b)
		elseif o.sides == "square" then
			return max(a, b)
		elseif o.sides == "octagon" then
			return max(a, b, (a + b) * 0.7071)
		end
		return fail("spire sides must be \"round\", \"square\" or \"octagon\"")
	end
	local base = o.y - rise * curve(max(o.overhang - 0.5, 0) / reach)
	local main = material(o.block)
	local trim = o.trim and material(o.trim)
	local tops = skin(floor(o.x - reach), floor(o.z - reach), ceil(o.x + reach), ceil(o.z + reach), function(x, z)
		local d = distance(x, z)
		if d < reach then
			return base + rise * curve(1 - d / reach)
		end
		return nil
	end, function(x, z)
		return trim and distance(x, z) > reach - 1.2 and trim or main
	end, 1)
	local x, z = floor(o.x), floor(o.z)
	local y = ceil(tops[x][z])
	if o.finial then
		-- A slab would leave a gap under the tip.
		if tops[x][z] % 1 ~= 0 then
			set(x, y - 1, z, main(x, y - 1, z).full)
		end
		for _, block in type(o.finial) == "table" and o.finial or { o.finial } do
			set(x, y, z, block)
			y += 1
		end
	end
	return y - 1
end

-- Cloth colours: one material function per stripe.
local function stripes(colors, width)
	local mats = {}
	for i, c in type(colors) == "table" and colors or { colors } do
		mats[i] = material(c)
	end
	return function(i)
		return mats[floor(i / width) % #mats + 1]
	end
end

function awning(t)
	local o = options("awning", t, {
		x1 = REQUIRED, x2 = REQUIRED, z1 = REQUIRED, z2 = REQUIRED, y = REQUIRED, facing = REQUIRED,
		colors = { "mangrove", "birch" }, stripe = 1, drop = "", hem = true, post = "", ground = "",
	})
	box(o)
	if not OPPOSITE[o.facing] then
		fail("awning facing must be north, south, east or west")
	end
	local across_x = o.facing == "north" or o.facing == "south"
	local depth = across_x and o.z2 - o.z1 or o.x2 - o.x1
	local drop = o.drop or max(depth * 0.6, 0.5)
	local color = stripes(o.colors, o.stripe)
	-- 0 at the wall, 1 at the front edge.
	local function out(x, z)
		if depth == 0 then
			return 1
		end
		local d = o.facing == "south" and z - o.z1 or o.facing == "north" and o.z2 - z or o.facing == "east" and x - o.x1 or o.x2 - x
		return d / depth
	end
	local function height(x, z)
		return o.y - drop * (1 - (1 - out(x, z)) ^ 1.6)
	end
	local function pick(x, z)
		return color(across_x and x - o.x1 or z - o.z1)
	end
	skin(o.x1, o.z1, o.x2, o.z2, height, pick, 0.5)
	local edge = ceil(half(o.y - drop)) - 1
	-- A customer stands on the ground in front and must see in under the hem.
	local front = o.facing == "south" and { (o.x1 + o.x2) // 2, o.z2 + 1 } or o.facing == "north" and { (o.x1 + o.x2) // 2, o.z1 - 1 } or o.facing == "east" and { o.x2 + 1, (o.z1 + o.z2) // 2 } or { o.x1 - 1, (o.z1 + o.z2) // 2 }
	local seen, stand = pcall(ground, front[1], front[2], { from = edge - 1 })
	if seen and stand then
		local clear = edge - (o.hem and 1 or 0) - stand
		if clear >= 0 and clear < 3 then
			print("awning at (" .. front[1] .. ", " .. edge .. ", " .. front[2] .. ") leaves " .. clear .. " blocks open under its front edge, which hides what is inside from someone standing there; 3 or more shows it")
		end
	end
	for x = o.x1, o.x2 do
		for z = o.z1, o.z2 do
			if out(x, z) == 1 then
				local i = across_x and x - o.x1 or z - o.z1
				local corner = i == 0 or i == (across_x and o.x2 - o.x1 or o.z2 - o.z1)
				if corner and o.post then
					if not o.ground then
						fail("awning needs ground, the y of the ground block, when it has a post")
					end
					fill(x, o.ground + 1, z, x, edge, z, o.post)
				elseif o.hem then
					local f = pick(x, z)(x, edge, z)
					if f.trapdoor then
						set(x, edge, z, f.trapdoor .. "[open=true,half=top,facing=" .. OPPOSITE[o.facing] .. "]")
					end
				end
			end
		end
	end
end

-- An umbrella with no gaps: a dome of stairs and slabs in coloured segments, on a post.
function parasol(t)
	local o = options("parasol", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, r = 3, height = "", rise = "", colors = { "red_wool", "white_wool" }, segments = 8, hem = true, post = "birch_fence", tip = "",
	})
	if o.r < 1.5 then
		fail("parasol needs a radius of at least 1.5")
	end
	local height, rise = o.height or max(3, o.r * 0.9), o.rise or max(o.r * 0.45, 1)
	local color = stripes(o.colors, 1)
	local function dist(x, z)
		return sqrt((x - o.x) ^ 2 + (z - o.z) ^ 2)
	end
	local rim = o.r + 0.35
	local function top(x, z)
		local d = dist(x, z)
		return d <= rim and o.y + height + rise * (1 - (d / rim) ^ 2) or nil
	end
	local function pick(x, z)
		return color(floor(((math.atan2(z - o.z, x - o.x) + pi) / (2 * pi) * o.segments) % o.segments))
	end
	local a, b = ceil(o.r), ceil(o.r)
	skin(floor(o.x) - a, floor(o.z) - b, ceil(o.x) + a, ceil(o.z) + b, top, pick, 0.5)
	local peak = ceil(half(top(o.x, o.z)))
	for y = o.y, peak do
		if get(o.x, y, o.z) ~= "air" then
			break
		end
		set(o.x, y, o.z, o.post)
	end
	if o.tip then
		set(o.x, peak + 1, o.z, o.tip)
	end
	return peak
end

-- A post from the ground, or `y`, up to whatever is above it, so it always meets what it holds.
function support(t)
	-- Posts stand in water as well as in air.
	local function open(x, y, z)
		local b = get(x, y, z)
		return b == "air" or string.match(b, "^water") ~= nil
	end
	local o = options("support", t, { x = REQUIRED, z = REQUIRED, y = "", top = "", block = "oak_fence", width = 1, max = 80, foot = "", cap = "" })
	if o.y and o.top and o.top < o.y then
		fail("support: top is the highest block of the post and y the lowest, so top cannot be below y")
	end
	local met, why = 0, "there is no ground there"
	for x = o.x, o.x + o.width - 1 do
		for z = o.z, o.z + o.width - 1 do
			local y = o.y
			if not y and o.top then
				local g = ground(x, z, { from = o.top })
				y = g and g + 1
			elseif not y then
				-- Start under what is held up, not on top of it: the first floor below open air.
				local g = ground(x, z)
				while g and not y do
					local below = ground(x, z, { from = g - 1 })
					if below and below < g - 1 and open(x, below + 1, z) then
						y = below + 1
					end
					g = below
				end
			end
			if y then
				local top = y
				while top - y < o.max and open(x, top, z) and not (o.top and top > o.top) do
					top += 1
				end
				if top == y then
					why = "the post would start at y=" .. y .. ", where there is already " .. get(x, y, z)
				elseif top - y >= o.max then
					why = "it looked up from y=" .. y .. " and found only air for " .. o.max .. " blocks"
				end
				if top - y < o.max and top > y then
					fill(x, y, z, x, top - 1, z, o.block)
					if o.foot then
						set(x, y, z, o.foot)
					end
					if o.cap then
						set(x, top - 1, z, o.cap)
					end
					met = max(met, top)
				end
			end
		end
	end
	if met == 0 then
		fail("support found nothing to hold up at (" .. o.x .. ", " .. o.z .. "): " .. why .. ". Place it after what it holds, straight underneath. y is the lowest block of the post, and top is the highest if nothing is above it yet")
	end
	return met
end

-- Reshapes the ground around a building site so it runs into it at height y.
function blend(t)
	local o = options("blend", t, { piece = "", x1 = "", z1 = "", x2 = "", z2 = "", x = "", z = "", r = "", points = "", y = REQUIRED, reach = "", seed = 0 })
	local cells = {}
	local function add(x, z)
		table.insert(cells, x)
		table.insert(cells, z)
	end
	if o.piece then
		-- Only what stands near the ground, not roofs and flags that hang over it.
		cells = columns_of(o.piece, floor(o.y) - 2, floor(o.y) + 4)
	elseif o.x1 and o.x2 and o.z1 and o.z2 then
		box(o)
		for x = floor(o.x1), floor(o.x2) do
			for z = floor(o.z1), floor(o.z2) do
				add(x, z)
			end
		end
	elseif o.x and o.z and o.r then
		for x = floor(o.x - o.r), ceil(o.x + o.r) do
			for z = floor(o.z - o.r), ceil(o.z + o.r) do
				if (x - o.x) ^ 2 + (z - o.z) ^ 2 <= (o.r + 0.5) ^ 2 then
					add(x, z)
				end
			end
		end
	else
		fail("blend needs the site: piece=\"name\", x1,z1,x2,z2, or x,z,r")
	end
	if #cells == 0 then
		fail("nothing of that piece stands near y=" .. o.y .. "; y is the top ground block that should meet it")
	end
	local lx, lz, hx, hz = math.huge, math.huge, -math.huge, -math.huge
	for i = 1, #cells, 2 do
		lx, hx, lz, hz = min(lx, cells[i]), max(hx, cells[i]), min(lz, cells[i + 1]), max(hz, cells[i + 1])
	end
	local out = ceil((o.reach or 40) * 1.35) + 2
	local land = terrain({ x1 = lx - out, z1 = lz - out, x2 = hx + out, z2 = hz + out })
	local n = land:meet(cells, o.y, o.reach, o.seed)
	land:build({ top = "sand", soil = "dirt", rock = "stone", beach = 0, steep = 99, density = 0 })
	return n
end

function canopy(t)
	local o = options("canopy", t, {
		x1 = REQUIRED, x2 = REQUIRED, z1 = REQUIRED, z2 = REQUIRED, y = REQUIRED,
		height = 4, colors = { "birch", "mangrove" }, stripe = 2, sag = "", lift = "", post = "spruce_fence",
	})
	box(o)
	local cx, cz = (o.x1 + o.x2) / 2, (o.z1 + o.z2) / 2
	local rx, rz = max((o.x2 - o.x1) / 2, 0.5), max((o.z2 - o.z1) / 2, 0.5)
	local color = stripes(o.colors, o.stripe)
	local wide = rx >= rz
	-- Small cloth hangs less, or neighbouring columns would tear apart.
	local short = min(rx, rz)
	local sag, lift = min(o.sag or 1.5, short * 0.3), min(o.lift or 0.5, short * 0.12)
	local function height(x, z)
		local u, v = ((x - cx) / rx) ^ 2, ((z - cz) / rz) ^ 2
		return o.y + o.height - sag * (1 - (u + v) / 2) + lift * u * v
	end
	if o.post then
		for _, x in { o.x1, o.x2 } do
			for _, z in { o.z1, o.z2 } do
				fill(x, o.y, z, x, ceil(half(height(x, z))) - 1, z, o.post)
			end
		end
	end
	skin(o.x1, o.z1, o.x2, o.z2, height, function(x, z)
		return color(wide and x - o.x1 or z - o.z1)
	end, 0.5)
end

-- A one-block-wide branch through some points. Every block touches the next one's face.
local function limb(points, block)
	local cx, cy, cz
	for i = 1, #points - 1 do
		local a, b = points[i], points[i + 1]
		local steps = ceil(max(abs(b[1] - a[1]), abs(b[2] - a[2]), abs(b[3] - a[3])) * 4) + 1
		for k = 0, steps do
			local u = k / steps
			local x, y, z = floor(a[1] + (b[1] - a[1]) * u + 0.5), floor(a[2] + (b[2] - a[2]) * u + 0.5), floor(a[3] + (b[3] - a[3]) * u + 0.5)
			if not cx then
				cx, cy, cz = x, y, z
				block(x, y, z)
			end
			if x ~= cx then
				block(x, cy, cz)
			end
			if z ~= cz then
				block(x, cy, z)
			end
			if y ~= cy then
				block(x, y, z)
			end
			cx, cy, cz = x, y, z
		end
	end
end

-- Cloth held at its corners and filled by the wind, with no gaps at any angle.
function sail(t)
	local o = options("sail", t, { corners = REQUIRED, wind = REQUIRED, block = "white_wool", stripe = 2, belly = 0.22, arch = 0.12 })
	local c = o.corners
	if type(c) ~= "table" or #c < 3 or #c > 4 then
		fail("sail needs 3 or 4 corners, as {{x,y,z}, ...}: along the yard first, then back along the foot")
	end
	local a, b, d, e = c[1], c[2], c[3], c[4]
	if #c == 3 then
		a, b, d, e = c[1], c[1], c[2], c[3]
	end
	local function flat(u, v, i)
		return (a[i] * (1 - u) + b[i] * u) * (1 - v) + (e[i] * (1 - u) + d[i] * u) * v
	end
	local function length(p, q)
		return sqrt((p[1] - q[1]) ^ 2 + (p[2] - q[2]) ^ 2 + (p[3] - q[3]) ^ 2)
	end
	local wide = max(length(a, b), length(e, d), 1)
	local tall = max(length(a, e), length(b, d), 1)
	-- Across the cloth, and level, whichever way it hangs.
	local ax, az = (b[1] + d[1]) - (a[1] + e[1]), (b[3] + d[3]) - (a[3] + e[3])
	local size = sqrt(ax * ax + az * az)
	if size < 0.5 then
		fail("this sail has no width seen from above; give its corners in order, along the yard first and then back along the foot")
	end
	local nx, nz = -az / size, ax / size
	local wx, wz = o.wind[1] or 0, o.wind[2] or 0
	local blow = sqrt(wx * wx + wz * wz)
	if blow == 0 then
		fail("wind is the direction it blows towards, such as wind={1,0} for east")
	end
	local push = (nx * wx + nz * wz) / blow
	if push < 0 then
		nx, nz, push = -nx, -nz, -push
	end
	-- Sails along the ship still fill a little.
	local deep = o.belly * min(wide, tall) * max(push, 0.45)
	local function at(u, v)
		local out = deep * (0.88 * sin(pi * 0.72 * v) * max(sin(pi * u), 0) ^ 0.75 + 0.12 * sin(pi * v))
		return flat(u, v, 1) + nx * out, flat(u, v, 2) + o.arch * tall * v ^ 3 * sin(pi * u), flat(u, v, 3) + nz * out
	end
	-- One depth for every cell seen along the axis the cloth faces most.
	local along_x = abs(nx) > abs(nz)
	local cells, order = {}, {}
	local nu, nv = ceil(wide * 4), ceil(tall * 4)
	for i = 0, nu do
		for k = 0, nv do
			local u, v = i / nu, k / nv
			local x, y, z = at(u, v)
			local side, depth = floor((along_x and z or x) + 0.5), along_x and x or z
			local row = floor(y + 0.5)
			local key = side .. "," .. row
			local cell = cells[key]
			if not cell then
				cell = { side, row, depth, 0, u, v, 1 }
				cells[key] = cell
				table.insert(order, cell)
			else
				cell[3], cell[5], cell[6], cell[7] = cell[3] + depth, cell[5] + u, cell[6] + v, cell[7] + 1
			end
		end
	end
	-- The average depth of a cell keeps the cloth smooth.
	for _, cell in order do
		cell[3] = floor(cell[3] / cell[7] + 0.5)
		cell[4] = cell[3]
	end
	local colors = type(o.block) == "table" and o.block or { o.block }
	for _, cell in order do
		local side, row, near, far = unpack(cell)
		local u, v = cell[5] / cell[7], cell[6] / cell[7]
		-- Reach the next cells, so no light shows through a step.
		for _, d in { { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } } do
			local other = cells[(side + d[1]) .. "," .. (row + d[2])]
			if other then
				far = max(far, other[3] - 1)
			end
		end
		local block
		if type(o.block) == "function" then
			block = o.block(u, v)
		else
			block = colors[floor(u * wide / o.stripe) % #colors + 1]
		end
		if block then
			-- Cloth goes around masts, ropes and hulls instead of cutting through them.
			local cloth = { only = "air,replaceable,*_wool," .. string.gsub(block, "%[.*", "") }
			if along_x then
				place(shape.box(near, row, side, far, row, side), block, cloth)
			else
				place(shape.box(side, row, near, side, row, far), block, cloth)
			end
		end
	end
	return at
end

local HEADINGS = { north = 0, east = 90, south = 180, west = 270 }

-- A boat's body at any size and angle: curved both ways, hollow, watertight and dry inside.
function hull(t)
	local o = options("hull", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, length = REQUIRED, heading = "north", width = "", side = "", draft = "",
		bow = "", stern = "", transom = "", block = "spruce_planks", bottom = "", bands = "", deck = "", rail = 1, decks = "",
	})
	local L = o.length
	if L < 5 then
		fail("hull needs a length of 5 or more")
	end
	local big = L >= 14
	-- Short boats are wider for their length, or there is no room for a curve.
	local W = max(o.width or L * (big and 0.28 or 0.48), 3)
	local transom = o.transom or (big and 0.55 or 0.75)
	local side = max(o.side or L * 0.09, 1)
	local draft = max(o.draft or L * 0.08, 1)
	local bow, stern = o.bow or L * (big and 0.07 or 0.13), o.stern or (big and L * 0.13 or 0.5)
	local deck = o.deck
	if deck == nil then
		deck = big and "spruce_planks" or false
	end
	local angle = type(o.heading) == "string" and HEADINGS[o.heading] or o.heading
	if type(angle) ~= "number" then
		fail("heading is north, east, south, west, or degrees clockwise from north")
	end
	local r = math.rad(angle)
	local fx, fz = sin(r), -cos(r)
	if angle % 90 == 0 then
		fx, fz = floor(fx + 0.5), floor(fz + 0.5)
	end
	local floor_y = floor(side + 0.001) - o.rail
	local function deck_at(n)
		local up = floor_y
		for _, d in o.decks or {} do
			if n >= d[1] and n <= d[2] then
				up = max(up, floor_y + d[3])
			end
		end
		return up
	end
	local function curve(n)
		return side + (n > 0 and bow or stern) * abs(n) ^ 2.2
	end
	-- Where a raised deck is higher than the curve of the sides, they rise with it.
	local function top(n)
		return deck and deck_at(n) > floor_y and max(curve(n), deck_at(n) + o.rail) or curve(n)
	end
	local function keel(n)
		return n > 0 and -draft + (draft + side * 0.5) * n ^ 5 or -draft + draft * 0.8 * abs(n) ^ 4
	end
	local function beam_at(n)
		return W / 2 * (n > 0 and 1 - n ^ 2.6 or 1 - (1 - transom) * abs(n) ^ 2.4)
	end
	-- Whether a spot lies within the hull's outer shape. `open` leaves out its upper limit.
	local function within(s, q, h, open)
		local n = s / (L / 2)
		if abs(n) > 1 then
			return false
		end
		local up, low = top(n), keel(n)
		if h < low - 0.5 or not open and h > up + 0.001 then
			return false
		end
		local rise = min((h - low + 0.5) / (curve(n) - low + 0.5), 1)
		local full = min(rise / 0.55, 1) ^ 0.5
		-- The sides lean in slightly again above their widest point.
		local lean = big and rise > 0.6 and 1 - (rise - 0.6) * 0.18 or 1
		return abs(q) <= max(beam_at(n) * full * lean, 0.55)
	end
	local walls, sides = material(o.block), {}
	local keel = type(o.bottom) == "table" and material(o.bottom)
	if o.bands then
		for k, b in o.bands do
			if type(k) ~= "number" or type(b) ~= "string" then
				fail("bands lists blocks by row below the rail, such as bands={[1]=\"yellow_terracotta\", [3]=\"red_terracotta\"}")
			end
			sides[k] = b
		end
	end
	local reach = ceil(L / 2 + W / 2) + 1
	local high = side + max(bow, stern)
	for _, d in o.decks or {} do
		high = max(high, floor_y + d[3] + o.rail)
	end
	high = ceil(high) + 1
	for dx = -reach, reach do
		for dz = -reach, reach do
			local s, q = dx * fx + dz * fz, -dx * fz + dz * fx
			local n = s / (L / 2)
			if abs(n) <= 1 and abs(q) <= W / 2 + 1 then
				local x, z = o.x + dx, o.z + dz
				local up = top(n)
				local level = deck_at(n)
				-- Where the deck steps up, a wall closes the space below it.
				local step = nil
				for _, d in { 1, -1 } do
					local lower = deck_at((s + d) / (L / 2))
					if deck and lower < level then
						step = lower
					end
				end
				for h = -ceil(draft) - 1, high do
					if within(s, q, h) then
						local wall = walls(x, o.y + h, z)
						local shell = not within(s, q, h - 1, true) or not within(s, q, h + 1, true)
						for _, d in { { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } } do
							local a, b = dx + d[1], dz + d[2]
							shell = shell or not within(a * fx + b * fz, -a * fz + b * fx, h, true)
						end
						if shell then
							local b = sides[floor(up - h + 0.001)]
							if h <= 0 and o.bottom then
								b = keel and keel(x, o.y + h, z).full or o.bottom
							end
							set(x, o.y + h, z, b or wall.full)
							-- Half steps make the rail's curve smoother.
							if wall.slab and not within(s, q, h + 1) and up - h >= 0.5 then
								set(x, o.y + h + 1, z, wall.slab .. "[type=bottom]")
							end
						elseif deck and h == level then
							set(x, o.y + h, z, deck)
						elseif step and h > step and h < level then
							set(x, o.y + h, z, wall.full)
						else
							set(x, o.y + h, z, "air")
						end
					end
				end
			end
		end
	end
	local ship = { deck = o.y + (deck and floor_y or -ceil(draft) + 1), length = L, width = W, heading = angle }
	-- A block position: `forward` and `right` of the middle, `up` from the deck, all in blocks.
	function ship.at(forward, right, up)
		return floor(o.x + forward * fx - (right or 0) * fz + 0.5), floor(ship.deck + (up or 0) + 0.5), floor(o.z + forward * fz + (right or 0) * fx + 0.5)
	end
	-- The y of the deck's floor at `forward` blocks from the middle, on raised decks too.
	function ship.floor(forward)
		return deck and o.y + floor(deck_at(max(-1, min(1, forward / (L / 2)))) + 0.001) or ship.deck
	end
	-- The y of the rail at `forward` blocks from the middle.
	function ship.rail(forward)
		return o.y + floor(top(max(-1, min(1, forward / (L / 2)))) + 0.001)
	end
	return ship
end

-- A mast standing through the deck, with its yards and square sails hung in front of it.
function mast(t)
	local o = options("mast", t, {
		ship = "", forward = 0, x = "", y = "", z = "", heading = "", height = 24, thick = 1, yards = "", brace = 0, wind = "",
		cloth = "white_wool", stripe = 2, belly = 0.22, clear = 3, furled = false, block = "stripped_spruce_wood", spar = "dark_oak_wood",
	})
	local x, y, z = o.x, o.y, o.z
	if o.ship then
		local sx, _, sz = o.ship.at(o.forward, 0, 0)
		x, z = sx, sz
		y = o.ship.floor(o.forward)
	end
	if not (x and y and z) then
		fail("mast needs ship and forward, or x, y, z with y the deck it stands in")
	end
	local angle = o.heading or o.ship and o.ship.heading or 0
	angle = type(angle) == "string" and HEADINGS[angle] or angle
	if type(angle) ~= "number" then
		fail("heading is north, east, south, west, or degrees clockwise from north")
	end
	local yards = {}
	for i, yd in o.yards or {} do
		if type(yd) ~= "table" or type(yd[1]) ~= "number" or type(yd[2]) ~= "number" then
			fail("yards lists {height above the deck, half its length}, such as yards={{13,8},{21,6}}")
		end
		yards[i] = yd
	end
	table.sort(yards, function(a, b) return a[1] < b[1] end)
	-- The way the sails face: ahead, swung by `brace`, on the side the wind blows towards.
	local r = math.rad(angle + o.brace)
	local fx, fz = sin(r), -cos(r)
	local wx, wz = fx, fz
	if o.wind then
		wx, wz = o.wind[1] or 0, o.wind[2] or 0
	end
	local face = fx * wx + fz * wz < 0 and -1 or 1
	local ahead = (o.thick - 1) / 2 + 1
	local function out(h, across, more)
		local d = (ahead + (more or 0)) * face
		return { x + fx * d - fz * across, y + h, z + fz * d + fx * across }
	end
	local result = { top = { x, y + o.height, z }, yards = {} }
	for i, yd in yards do
		local h, half = yd[1], yd[2]
		local under = yards[i - 1]
		-- The foot clears the yard below it, or the heads of the crew.
		local foot = under and under[1] + 1 or o.clear + 1
		if h - foot < 2 then
			fail(("the yard at %d leaves no room for a sail above %s; raise it or lower `clear`"):format(h, under and "the yard at " .. under[1] or "the deck"))
		end
		if o.furled then
			line(out(h - 1, -half * 0.9), out(h - 1, half * 0.9), type(o.cloth) == "string" and o.cloth or "white_wool")
		else
			local cloth = o.cloth
			if type(cloth) == "function" then
				cloth = function(u, v) return o.cloth(u, v, i) end
			end
			local low = under and min(half * 1.08, under[2]) or half * 1.08
			sail({ corners = { out(h - 1, -half * 0.94), out(h - 1, half * 0.94), out(foot, low), out(foot, -low) }, wind = { wx, wz }, block = cloth, stripe = o.stripe, belly = o.belly })
		end
	end
	-- Wood goes in last, so it stays whole.
	for _, yd in yards do
		local left, right = out(yd[1], -yd[2]), out(yd[1], yd[2])
		line(left, right, o.spar)
		table.insert(result.yards, { left = left, right = right })
	end
	local bottom = y
	while bottom > y - 16 and string.find(get(x, bottom - 1, z), "air", 1, true) do
		bottom -= 1
	end
	local wide = (o.thick - 1) / 2
	for h = bottom - y, o.height do
		-- Thinner above the first yard.
		local w = h <= (yards[1] and yards[1][1] or o.height * 0.5) and wide or max(wide - 1, 0)
		for dx = -ceil(w), ceil(w) do
			for dz = -ceil(w), ceil(w) do
				if dx * dx + dz * dz <= (w + 0.3) ^ 2 then
					set(x + dx, y + h, z + dz, o.block)
				end
			end
		end
	end
	return result
end

-- Leaves that stay when there is no log near them.
local function lasting(leaves)
	return (string.gsub(leaves, "([%w_:]+_leaves)(%[?)", function(name, bracket)
		return bracket == "[" and name .. "[persistent=true," or name .. "[persistent=true]"
	end))
end

-- What a trunk may grow through. Anything else was built on purpose.
local WILD = "air,replaceable,*_leaves,*_sapling,dirt,coarse_dirt,rooted_dirt,grass_block,podzol,mycelium,moss_block,pale_moss_block,mud,sand,red_sand,gravel,clay,snow,snow_block,*_tulip,dandelion,poppy,allium,azure_bluet,oxeye_daisy,cornflower,blue_orchid,lily_of_the_valley,sunflower,lilac,rose_bush,peony,red_mushroom,brown_mushroom,sweet_berry_bush,bamboo,sugar_cane"

function tree(t)
	local o = options("tree", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, kind = "round", height = "", spread = "", log = "", leaves = "", seed = "", tufts = "", lean = "", snow = false,
	})
	local KINDS = {
		round = { height = 12, spread = 0.46, lean = 0.08, log = "oak_wood", leaves = "3 oak_leaves, 1 azalea_leaves" },
		pads = { height = 16, spread = 0.45, lean = 0.12, log = "dark_oak_wood", leaves = "3 oak_leaves, 1 mangrove_leaves" },
		conifer = { height = 18, spread = 0.2, lean = 0, log = "spruce_wood", leaves = "4 spruce_leaves, 1 dark_oak_leaves" },
		palm = { height = 12, spread = 0.55, lean = 0.4, log = "8 jungle_wood, 1 mud_bricks, 3 stripped_spruce_wood", leaves = "jungle_leaves" },
		birch = { height = 13, spread = 0.36, lean = 0.1, log = "5 birch_wood, 1 diorite", leaves = "4 birch_leaves, 1 oak_leaves" },
		acacia = { height = 11, spread = 0.65, lean = 0.3, log = "acacia_wood", leaves = "acacia_leaves" },
		jungle = { height = 28, spread = 0.36, lean = 0.04, log = "jungle_wood", leaves = "4 jungle_leaves, 1 oak_leaves" },
		mushroom = { height = 10, spread = 0.5, lean = 0.12, log = "mushroom_stem", leaves = "red_mushroom_block" },
		dead = { height = 12, spread = 0.4, lean = 0.15, log = "stripped_spruce_wood", leaves = "spruce_leaves" },
	}
	local kind = KINDS[o.kind] or fail("tree kind must be round, pads, birch, acacia, jungle, conifer, palm, mushroom or dead")
	local H = o.height or kind.height
	local R = max((o.spread or kind.spread * H), 1)
	local log, leaves = o.log or kind.log, lasting(o.leaves or kind.leaves)
	if type(o.lean or 0) ~= "number" or abs(o.lean or 0) > 0.8 then
		fail("tree lean is how far the top moves sideways as a share of the height, from 0 to 0.8")
	end
	local seed = o.seed or floor(rand(o.x, o.y, o.z, 9) * 100000)
	local count = 0
	local function r(a, b)
		count += 1
		return a + (b - a) * rand(count, 3, 5, seed)
	end
	local lean, toward = H * (o.lean or kind.lean), r(0, 2 * pi)
	local function trunk(u)
		-- Leans more towards the top, with a slight bend.
		local d = lean * u ^ 1.6
		return o.x + cos(toward) * d + sin(u * 5 + toward) * min(lean * 0.5, 0.6), o.y + H * u, o.z + sin(toward) * d
	end
	local thick = max(H / 20 - 0.5, 0)
	if o.kind == "jungle" then
		thick = max(H / 18, 0.8)
	end
	if o.kind == "palm" then
		thick = max(H / 13 - 0.35, 0)
	end
	local crown = o.kind == "conifer" and 0.86 or (o.kind == "palm" or o.kind == "mushroom") and 1 or 0.82
	local points = {}
	for i = 0, 6 do
		local x, y, z = trunk(crown * i / 6)
		points[i + 1] = { x, y, z, max(thick * (1.35 - (o.kind == "conifer" and 1.35 or 0.9) * i / 6), 0) }
	end
	local mine, met, first = {}, 0, nil
	local function wood(x, y, z)
		local key = x .. "," .. y .. "," .. z
		if mine[key] then
			return
		end
		mine[key] = true
		if place(shape.box(x, y, z, x, y, z), log, { only = WILD }) == 0 and y > o.y then
			local name = string.gsub(get(x, y, z), "%[.*", "")
			-- Its own trunk and branches do not count.
			if not string.find(log, name, 1, true) then
				met += 1
				first = first or name .. " at (" .. key .. ")"
			end
		end
	end
	limb(points, wood)
	if o.kind == "palm" and H >= 7 then
		-- A swollen foot, and steps on the ledges where the trunk leans.
		for _, s in { { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } } do
			if H >= 10 or r(0, 1) < 0.5 then
				wood(floor(o.x + 0.5) + s[1], o.y, floor(o.z + 0.5) + s[2])
			end
		end
	end
	-- Thick trunks may reach one block into the ground, but no deeper.
	place(shape.curve(points):intersect(shape.box(o.x - H * 2, o.y - 1, o.z - H * 2, o.x + H * 2, o.y + H * 2, o.z + H * 2)), log, { only = WILD })
	-- Roots flare out from the base.
	if H >= 8 and o.kind ~= "palm" and o.kind ~= "mushroom" then
		local n = H >= 14 and 5 or 3
		local turn = r(0, 2 * pi)
		for i = 1, n do
			local a = turn + i * 2 * pi / n + r(-0.3, 0.3)
			local d = thick * 1.35 + r(0.9, 1.6)
			local up = o.kind == "jungle" and H * r(0.1, 0.2) or 1 + thick
			limb({ { o.x + cos(a) * thick * 0.7, o.y + up, o.z + sin(a) * thick * 0.7 }, { o.x + cos(a) * d, o.y, o.z + sin(a) * d } }, wood)
		end
	end

	if o.kind == "palm" then
		local names = {}
		for name in string.gmatch(log, "[%a_]+") do
			names[name] = true
		end
		local function bark(x, y, z)
			return names[(string.gsub(get(x, y, z), "%[.*", ""))]
		end
		local reach = ceil(lean + thick + 2)
		local steps = {}
		for y = o.y, o.y + H do
			for x = floor(o.x) - reach, ceil(o.x) + reach do
				for z = floor(o.z) - reach, ceil(o.z) + reach do
					if get(x, y, z) == "air" then
						for _, s in { { "east", 1, 0 }, { "west", -1, 0 }, { "south", 0, 1 }, { "north", 0, -1 } } do
							if bark(x + s[2], y, z + s[3]) then
								if bark(x, y - 1, z) then
									table.insert(steps, { x, y, z, (rand(x, y, z, seed) < 0.2 and "mud_brick_stairs" or "jungle_stairs") .. "[facing=" .. s[1] .. "]" })
									break
								elseif bark(x, y + 1, z) then
									table.insert(steps, { x, y, z, "jungle_stairs[half=top,facing=" .. s[1] .. "]" })
									break
								end
							end
						end
					end
				end
			end
		end
		for _, p in steps do
			set(p[1], p[2], p[3], p[4])
		end
	end

	-- Leaves, remembering the highest in each spot of a tier so snow can lie on them.
	local tops = {}
	local function leaf(x, y, z, block)
		set_air(x, y, z, block or leaves)
		if o.snow then
			table.insert(tops, { x, y, z })
		end
	end
	local function clump(x, y, z, w, h, hang, flatness)
		for px = floor(x - w - 1), ceil(x + w + 1) do
			for pz = floor(z - w - 1), ceil(z + w + 1) do
				local flat = ((px - x) / w) ^ 2 + ((pz - z) / w) ^ 2
				local lowest, highest
				for py = floor(y - h), ceil(y + h + 1) do
					local up = (py - y) / h
					-- The underside is flatter than the top.
					local d = flat + (up < 0 and (up * flatness) ^ 2 or up ^ 2)
					if d + (noise(px / 2.2, py / 2.2, pz / 2.2, seed) - 0.5) * 1.3 < 0.95 then
						leaf(px, py, pz)
						lowest, highest = lowest or py, py
					end
				end
				if lowest and hang > 0 and flat > 0.25 and rand(px, 1, pz, seed) < 0.22 then
					for k = 1, ceil(rand(px, 2, pz, seed) * hang) do
						set_air(px, lowest - k, pz, leaves)
					end
				end
				if highest and o.tufts and rand(px, 4, pz, seed) < 0.6 then
					set_air(px, highest + 1, pz, o.tufts)
				end
			end
		end
	end

	if o.kind == "conifer" then
		local bottom = o.y + ceil(H * 0.14)
		local top = o.y + H
		for y = bottom, top do
			local u = (y - bottom) / (top - bottom)
			local x, _, z = trunk(min((y - o.y) / H, 0.96))
			-- Each tier is widest at its bottom and tucks in under the next.
			local tier = ((y - bottom) % 3) / 3
			local w = R * (1 - u) ^ 0.85 * (1.08 - 0.62 * tier) + (top - y > 2 and 0.9 or 0.3)
			for px = floor(x - w), ceil(x + w) do
				for pz = floor(z - w), ceil(z + w) do
					local d = sqrt((px - x) ^ 2 + (pz - z) ^ 2)
					if d <= w + (rand(px, y, pz, seed) - 0.5) * 0.9 and (d < 1.2 or top - y < 3 or rand(px, y, pz, seed + 1) > 0.14) then
						-- Branch tips droop.
						leaf(px, d > w - 0.8 and w > 2 and y - 1 or y, pz)
					end
				end
			end
		end
		leaf(floor(o.x + 0.5), top + 1, floor(o.z + 0.5))
	elseif o.kind == "palm" then
		local x, y, z = trunk(1)
		local n = R > 7 and 8 or R > 4 and 7 or 6
		local turn = r(0, 2 * pi)
		local wide = R > 8 and 1.7 or R > 4.5 and 1.15 or 0.7
		-- Each frond is a ribbon: narrow at the stem, widest a third of the way out, then hanging at the tip.
		local top = {}
		for i = 1, n do
			local a = turn + i * 2 * pi / n + r(-0.16, 0.16)
			local long = R * r(0.85, 1.12)
			-- Every other frond starts lower and hangs further, so the crown has two layers.
			local low = i % 2 == 0
			local rise, drop = R * (low and r(0.05, 0.14) or r(0.22, 0.34)), R * (low and r(0.6, 0.8) or r(0.35, 0.5))
			local steps = ceil(long * 3)
			for k = 0, steps do
				local u = k / steps
				local px, pz = x + cos(a) * long * u, z + sin(a) * long * u
				local py = y + 1 + rise * sin(min(u * 1.5, 1) * pi) - drop * u ^ 2.4
				local w = wide * (u < 0.35 and 0.45 + 1.57 * u or 1 - 0.75 * ((u - 0.35) / 0.65) ^ 1.5)
				for side = -ceil(w * 2), ceil(w * 2) do
					local v = side / 2
					if abs(v) <= w then
						-- The sides fold down a little from the rib.
						local bx, by, bz = floor(px - sin(a) * v + 0.5), floor(py - abs(v) * 0.45 + 0.5), floor(pz + cos(a) * v + 0.5)
						local key = bx .. "," .. bz .. "," .. i
						local seen = top[key]
						if not seen then
							top[key] = { bx, by, bz, u, by }
						else
							seen[2], seen[5] = max(seen[2], by), min(seen[5], by)
						end
					end
				end
			end
		end
		local under = o.leaves == nil and "mangrove_leaves[persistent=true]" or leaves
		for _, p in top do
			-- A paler underside where fronds are thick, and longer strands at the ends.
			leaf(p[1], p[2], p[3])
			for k = p[5], p[2] - 1 do
				set_air(p[1], k, p[3], under)
			end
			if R > 4.5 and p[4] < 0.75 then
				set_air(p[1], p[2] - 1, p[3], under)
			end
			if p[4] > 0.9 then
				for k = 1, R > 6 and 2 or 1 do
					set_air(p[1], p[5] - k, p[3], under)
				end
			end
		end
		for _, p in top do
			if o.tufts and rand(p[1], 4, p[3], seed) < 0.85 then
				set_air(p[1], p[2] + 1, p[3], o.tufts)
			end
		end
		for px = floor(x), floor(x) + 1 do
			for pz = floor(z), floor(z) + 1 do
				set_air(px, floor(y + 1.5), pz, leaves)
			end
		end
		-- Fruit against the top of the trunk.
		for i = 1, R > 6 and 3 or 2 do
			local a = turn + i * 2.3
			set_air(floor(x + cos(a) * 1.1 + 0.5), floor(y + 0.5), floor(z + sin(a) * 1.1 + 0.5), "stripped_dark_oak_wood")
		end
	elseif o.kind == "acacia" then
		-- Two or three flat crowns at different heights, each on its own bent branch.
		local n = R > 6 and 3 or 2
		local turn = r(0, 2 * pi)
		for i = 1, n do
			local a = turn + i * 2 * pi / n + r(-0.4, 0.4)
			local long, up = i == 1 and R * 0.15 or R * r(0.45, 0.65), i == 1 and 1 or r(0.68, 0.88)
			local x, y, z = trunk(0.5)
			local ex, ey, ez = x + cos(a) * long, o.y + H * up, z + sin(a) * long
			limb({ { x, y, z }, { x + cos(a) * long * 0.7, y + (ey - y) * 0.45, z + sin(a) * long * 0.7 }, { ex, ey, ez } }, wood)
			local w = R * (i == 1 and 0.72 or r(0.48, 0.6))
			for px = floor(ex - w - 1), ceil(ex + w + 1) do
				for pz = floor(ez - w - 1), ceil(ez + w + 1) do
					local d = sqrt((px - ex) ^ 2 + (pz - ez) ^ 2) + (noise(px / 2.5, pz / 2.5, i, seed) - 0.5) * 2
					if d < w then
						leaf(px, floor(ey), pz)
					end
					if d < w * 0.6 then
						leaf(px, floor(ey) + 1, pz)
					end
				end
			end
		end
	elseif o.kind == "mushroom" then
		-- A hollow cap: flat, domed or tall, chosen by the seed.
		local x, y, z = trunk(1)
		local tall = ({ 0.4, 0.75, 0.75, 1.5 })[1 + floor(r(0, 3.99))]
		local h = max(R * tall, 1.5)
		local red = string.find(leaves, "red_mushroom", 1, true)
		local base = floor(y + 0.5) - floor(h * 0.35)
		for py = 0, ceil(h) do
			local w = R * sqrt(max(1 - (py / (h + 0.5)) ^ 2, 0))
			local above = R * sqrt(max(1 - ((py + 1) / (h + 0.5)) ^ 2, 0))
			for px = floor(x - w - 1), ceil(x + w + 1) do
				for pz = floor(z - w - 1), ceil(z + w + 1) do
					local d = sqrt((px - x) ^ 2 + (pz - z) ^ 2)
					if d <= w + 0.3 and (d > min(above, w - 1) - 0.7 or py >= ceil(h) - 1) then
						local spot = red and noise(px / 1.6, (base + py) / 1.6, pz / 1.6, seed) > 0.72
						leaf(px, base + py, pz, spot and "mushroom_stem" or nil)
					end
				end
			end
		end
		limb({ { x, base, z }, { x, base + ceil(h) - 1, z } }, wood)
	else
		local giant = o.kind == "jungle"
		local pads = o.kind == "pads" or o.kind == "birch" or giant
		local n = pads and (giant and 7 or 5) or max(4, floor(H / 2.6))
		local turn = r(0, 2 * pi)
		for i = 1, n do
			local u = giant and 0.62 + 0.2 * (i - 1) / (n - 1) or (pads and 0.45 or 0.5) + 0.34 * (i - 1) / (n - 1)
			local a = turn + i * 2.4 + r(-0.25, 0.25)
			local long = R * (pads and r(0.8, 1.05) or r(0.55, 0.8)) * (1.15 - 0.5 * (i - 1) / (n - 1))
			local x, y, z = trunk(u * crown / 0.82)
			local ex, ey, ez = x + cos(a) * long, y + long * r(0.35, 0.6), z + sin(a) * long
			local branch = { { x, y, z, thick * 0.6 }, { x + cos(a) * long * 0.55, y + long * 0.15, z + sin(a) * long * 0.55, thick * 0.3 }, { ex, ey, ez, 0 } }
			limb(branch, wood)
			if thick > 0.5 then
				place(shape.path(branch), log, { only = WILD })
			end
			if o.kind == "dead" then
				for _, side in { -0.7, 0.6 } do
					local l = long * r(0.4, 0.6)
					limb({ { ex, ey, ez }, { ex + cos(a + side) * l, ey + l * r(0.5, 1), ez + sin(a + side) * l } }, wood)
				end
			elseif pads then
				clump(ex, ey + 1, ez, R * r(0.42, 0.56), max(R * 0.22, 1.3), 4, 2)
			else
				clump(ex, ey + 0.5, ez, R * r(0.44, 0.58), R * r(0.42, 0.52), 2, 1.3)
			end
		end
		if o.kind ~= "dead" then
			local x, y, z = trunk(crown)
			clump(x, y + 1, z, R * (pads and 0.6 or 0.64), max(R * (pads and 0.26 or 0.62), 1.2), pads and 4 or 1, pads and 2 or 1.3)
		end
	end
	for _, p in tops do
		local under = get(p[1], p[2], p[3])
		if (string.find(under, "_leaves", 1, true) or string.find(under, "mushroom", 1, true)) and rand(p[1], p[2], p[3], seed + 7) < 0.85 then
			set_air(p[1], p[2] + 1, p[3], rand(p[1], 8, p[3], seed) < 0.3 and "snow[layers=2]" or "snow[layers=1]")
		end
	end
	if met > 0 then
		print("The " .. o.kind .. " tree at (" .. o.x .. ", " .. o.y .. ", " .. o.z .. ") ran into " .. first .. ". " .. met .. " of its blocks were left out there. Move it, lean it less or change its seed.")
	end
end

function swirl(t)
	local o = options("swirl", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, r = REQUIRED,
		block = { "blue_concrete", "blue_wool", "purple_concrete" }, spark = "sea_lantern",
		arms = 3, turns = 1, depth = 0, width = "", hole = 0.1, gaps = 0.25, upright = false, seed = 0,
	})
	local colors = type(o.block) == "table" and o.block or { o.block }
	local width = o.width or o.r * 0.22
	local strands = max(1, floor(width * 1.3 + 0.5))
	local done = {}
	for arm = 1, o.arms do
		for s = 1, strands do
			-- Strands start and stop at different places, so the ends look torn.
			local id = arm * 100 + s
			local side = strands > 1 and (s - 1) / (strands - 1) - 0.5 or 0
			local first, last = 0.18 * rand(id, 1, 0, o.seed), 1 - 0.22 * rand(id, 2, 0, o.seed)
			local wobble = (rand(id, 3, 0, o.seed) - 0.5) * width * 0.25
			local steps = ceil(o.r * (2 + 2 * pi * o.turns) * 1.2)
			for i = floor(steps * first), ceil(steps * last) do
				local u = i / steps
				local taper = sin(pi * min(1, max(0, 0.08 + 0.92 * u))) ^ 0.6
				local radius = o.r * (o.hole + (1 - o.hole) * u) + side * width * taper + wobble * taper
				local a = 2 * pi * (o.turns * u + arm / o.arms)
				local dx, dz = cos(a) * radius, sin(a) * radius
				local down = -o.depth * (1 - u) ^ 2.2
				local x, y, z = o.x + dx, o.y + down, o.z + dz
				if o.upright then
					x, y, z = o.x + dx, o.y + dz, o.z + down
				end
				x, y, z = floor(x + 0.5), floor(y + 0.5), floor(z + 0.5)
				local key = x .. "," .. y .. "," .. z
				if radius > 0 and not done[key] then
					done[key] = true
					if noise(u * o.r * 0.7, id * 7.3, 0, o.seed) > o.gaps then
						local shade = floor((side + 0.5) * 0.999 * #colors + (rand(x, y, z, o.seed) - 0.5) * 0.9)
						local block = colors[min(#colors, max(1, shade + 1))]
						if o.spark and noise(u * o.r * 0.5, id * 3.1, 9, o.seed) > 0.78 then
							block = o.spark
						end
						set(x, y, z, block)
					end
				end
			end
		end
	end
end

-- Builds the shell of the blueprint: floors, walls, doorways and stairs, with nothing on top.
function raise_plan(t)
	local o = options("raise_plan", t or {}, { walls = "stone_bricks", floors = "oak_planks", stairs = "", doors = "", yard = "grass_block", only = "" })
	if not plan then
		fail("there is no plan yet; draw one with the blueprint tool")
	end
	local wall, ground = material(o.walls), material(o.floors)
	local tread = material(o.stairs or o.floors)
	local function wanted(level)
		return not o.only or plan.floors[level].name == o.only
	end
	for i, f in plan.floors do
		if wanted(i) then
			for _, c in f.inside do
				set(c[1], f.y, c[2], ground(c[1], f.y, c[2]).full)
			end
			for _, c in f.ground do
				set(c[1], f.y, c[2], o.yard)
			end
			for _, c in f.walls do
				for y = f.y, f.y + f.height do
					set(c[1], y, c[2], wall(c[1], y, c[2]).full)
				end
			end
		end
	end
	for _, d in plan.doors do
		if wanted(d.level + 1) then
			local y = plan.floors[d.level + 1].y
			for _, c in d.cells do
				fill(c[1], y + 1, c[2], c[1], y + 2, c[2], "air")
			end
			if o.doors and d.width <= 2 then
				local deep = #d.cells / d.width
				for i = 1, d.width do
					local c = d.cells[(i - 1) * deep + 1]
					-- The two leaves of a wide door open away from each other. Cells run west to east or north to south.
					local first = (d.facing == "north" or d.facing == "east") == (i == 1)
					local state = "[facing=" .. d.facing .. ",hinge=" .. ((d.width == 1 or first) and "left" or "right") .. ",half="
					set(c[1], y + 1, c[2], o.doors .. state .. "lower]")
					set(c[1], y + 2, c[2], o.doors .. state .. "upper]")
				end
			end
		end
	end
	for _, s in plan.stairs do
		local low, high = plan.floors[s.lower + 1], plan.floors[s.upper + 1]
		if wanted(s.lower + 1) or wanted(s.upper + 1) then
			for _, c in s.opening do
				set(c[1], high.y, c[2], "air")
			end
			if s.post then
				local x, z = s.post[1], s.post[2]
				fill(x, low.y + 1, z, x, high.y, z, wall(x, low.y, z).full)
			end
			for _, p in s.steps do
				local x, y, z = p.pos[1], p.pos[2], p.pos[3]
				local f = tread(x, y, z)
				if s.kind == "ladder" then
					set(x, y, z, "ladder[facing=" .. p.facing .. "]")
				else
					-- A spiral passes over its own lower steps, so only the straight ones are filled in below.
					if s.kind ~= "spiral" and y > low.y + 1 then
						fill(x, low.y + 1, z, x, y - 1, z, f.full)
					end
					set(x, y, z, (p.flat or not f.stairs) and f.full or f.stairs .. "[facing=" .. p.facing .. ",shape=straight]")
				end
			end
		end
	end
end

-- Whether a position lies in something on the map, or within `margin` blocks of it.
-- What terrain is made of, so scenery never eats into something built.
local EARTH = "air,replaceable,stone,andesite,diorite,granite,tuff,calcite,deepslate,grass_block,dirt,coarse_dirt,podzol,moss_block,gravel,sand,red_sand,sandstone,red_sandstone,terracotta,snow_block,mud,clay,water"

-- A boulder, outcrop or standing stone, sunk into the ground with an uneven surface.
function rock(t)
	local o = options("rock", t, {
		x = REQUIRED, y = REQUIRED, z = REQUIRED, r = 3, height = "", block = "3 stone, 2 andesite, 1 tuff", cap = "", lean = 0, toward = "", rough = "", layers = 0, seed = "", only = EARTH,
	})
	local seed = o.seed or floor(rand(o.x, o.y, o.z, 4) * 100000)
	local r, H = o.r, o.height or o.r * 1.3
	local rough = o.rough or min(max(r * 0.22, 0.5), 3)
	local toward = o.toward and (HEADINGS[o.toward] or tonumber(o.toward) or fail("rock toward is north, east, south, west, or degrees clockwise from north"))
	local way = toward and math.rad(toward) or rand(1, 2, 3, seed) * 2 * pi
	local dx, dz = sin(way), -cos(way)
	local squash, turn = 0.7 + 0.3 * rand(2, 2, 3, seed), rand(3, 2, 3, seed) * 180
	local body
	local function add(s)
		body = body and body:union(s, 1) or s
	end
	if H > r * 2 then
		-- Taller than wide: narrow at the foot, widest above the middle.
		local n = max(floor(H / 3), 3)
		local points = {}
		for i = 0, n do
			local u = i / n
			local w = r * (0.72 + 0.35 * sin(u * 2.6)) * (u > 0.85 and 0.75 or 1)
			points[i + 1] = { o.x + dx * o.lean * H * u ^ 1.3, o.y - 1 + (H - r * 0.6) * u, o.z + dz * o.lean * H * u ^ 1.3, max(w - 0.5, 0.3) }
		end
		add(shape.path(points))
	else
		local n = 2 + floor(rand(4, 2, 3, seed) * 2)
		for i = 1, n do
			local a, k = rand(i, 5, 3, seed) * 2 * pi, i == 1 and 0 or 0.45
			local s = i == 1 and 1 or 0.5 + 0.25 * rand(i, 6, 3, seed)
			add(shape.ellipsoid(o.x + cos(a) * r * k + dx * o.lean * H * 0.5, o.y + H * 0.3 * s, o.z + sin(a) * r * k * squash + dz * o.lean * H * 0.5, r * s, H * 0.7 * s, r * s * squash):rotate("y", turn, o.x, o.y, o.z))
		end
	end
	if rough > 0 then
		body = body:rough(rough, max(r * 0.9, 3), seed)
	end
	-- Overhanging shelves, for stacked stone.
	if o.layers > 0 then
		for i = 1, o.layers do
			local y = o.y + H * i / (o.layers + 1)
			body = body:subtract(shape.torus(o.x + dx * o.lean * (y - o.y), y, o.z + dz * o.lean * (y - o.y), r * 1.05, 0.4))
		end
	end
	place(body, o.block, { only = o.only })
	if o.cap then
		local x1, _, z1, x2, y2, z2 = body:bounds()
		for x = x1, x2 do
			for z = z1, z2 do
				local y, name = ground(x, z, { from = y2 + 1 })
				if y and y > o.y + H * 0.45 and name ~= "grass_block" and o.block and get(x, y + 1, z) == "air" then
					local side = max(abs(x - (x1 + x2) / 2) / (x2 - x1 + 1), abs(z - (z1 + z2) / 2) / (z2 - z1 + 1))
					if side < 0.46 then
						set(x, y, z, o.cap)
					end
				end
			end
		end
	end
	return o.y + H
end

-- A natural stone arch between two points on the ground.
function arch(t)
	local o = options("arch", t, { from = REQUIRED, to = REQUIRED, height = REQUIRED, r = 2.5, block = "3 stone, 2 andesite, 1 tuff", rough = 1, sweep = 0, seed = 0, only = EARTH })
	local a, b = o.from, o.to
	local dx, dz = b[1] - a[1], b[3] - a[3]
	local long = max(math.sqrt(dx * dx + dz * dz), 1)
	local points = {}
	for i = 0, 16 do
		local u = i / 16
		local up = sin(u * pi) ^ 0.75
		points[i + 1] = {
			a[1] + dx * u - dz / long * o.sweep * up, a[2] - 1 + (b[2] - a[2]) * u + o.height * up, a[3] + dz * u + dx / long * o.sweep * up,
			o.r * (1.35 - 0.5 * up) - 0.5,
		}
	end
	local body = shape.path(points)
	if o.rough > 0 then
		body = body:rough(o.rough, o.r * 2 + 2, o.seed)
	end
	return place(body, o.block, { only = o.only })
end

-- A winding tunnel or cavern. Only cuts through natural ground.
function cave(t)
	local o = options("cave", t, { points = REQUIRED, r = 3, rough = 1.2, floor = "", seed = 0, only = EARTH .. ",!water" })
	local dig = "stone,andesite,diorite,granite,tuff,calcite,deepslate,grass_block,dirt,coarse_dirt,podzol,moss_block,gravel,sand,red_sand,sandstone,red_sandstone,terracotta,snow_block,mud,clay,replaceable"
	local body = shape.curve(o.points, o.r):rough(o.rough, o.r * 1.6 + 2, o.seed)
	local n = place(body, "air", { only = dig })
	if o.floor then
		local x1, y1, z1, x2, y2, z2 = body:bounds()
		for x = x1, x2 do
			for z = z1, z2 do
				for y = y1, y2 do
					if get(x, y, z) == "air" and get(x, y - 1, z) ~= "air" then
						place(shape.box(x, y - 1, z, x, y - 1, z), o.floor, { only = dig })
						break
					end
				end
			end
		end
	end
	return n
end

-- A huge underground hall: an uneven floor and vault inside whatever rock is there, thinning out at the rim.
-- Returns floor(x,z) and roof(x,z), which are nil outside it.
function cavern(t)
	local o = options("cavern", t, { x = REQUIRED, z = REQUIRED, rx = REQUIRED, rz = REQUIRED, y = REQUIRED, height = REQUIRED, rough = 5, block = "", spikes = 0.012, spike = "", seed = 0, floor = "", cover = 6 })
	local edge = o.seed * 17.3
	local function inside(x, z)
		local a, b = (x - o.x) / o.rx, (z - o.z) / o.rz
		return sqrt(a * a + b * b) + (perlin(x / 23 + edge, z / 23) - 0.5) * 0.35
	end
	local function low(x, z)
		local e = inside(x, z)
		if e >= 1 then
			return nil
		end
		local given = type(o.floor) == "function" and o.floor(x, z)
		if given then
			return floor(given + 0.5)
		end
		return floor(o.y + (perlin(x / 19, z / 19 + edge) - 0.5) * 2 * o.rough + max(0, e - 0.75) ^ 2 * o.height * 4)
	end
	local function high(x, z)
		local e = inside(x, z)
		if e >= 1 then
			return nil
		end
		local top = floor(o.y + o.height * sqrt(max(0, 1 - e * e)) + (perlin(x / 13 + 40, z / 13 + edge) - 0.5) * 2 * o.rough)
		-- Never through the surface above.
		local sky = ground(x, z)
		return sky and min(top, sky - o.cover) or top
	end
	local cut = {}
	for x = floor(o.x - o.rx * 1.2), ceil(o.x + o.rx * 1.2) do
		for z = floor(o.z - o.rz * 1.2), ceil(o.z + o.rz * 1.2) do
			local a, b = low(x, z), high(x, z)
			if a and b and b > a + 2 then
				table.insert(cut, { x, z, a, b })
			end
		end
	end
	for _, c in cut do
		fill(c[1], c[3] + 1, c[2], c[1], c[4], c[2], "air")
		if o.block then
			fill(c[1], c[3] - 2, c[2], c[1], c[3], c[2], o.block, { only = "!air,water,lava" })
		end
	end
	for _, c in cut do
		local room = c[4] - c[3]
		if room > 14 and rand(c[1], 0, c[2], o.seed + 5) < o.spikes then
			local long = floor(room * (0.12 + 0.25 * rand(c[2], 1, c[1], o.seed + 6)))
			local block = o.spike or o.block or get(c[1], c[4] + 1, c[2])
			if block ~= "air" then
				local r = max(1.3, long / 4.5)
				for dx = -ceil(r), ceil(r) do
					for dz = -ceil(r), ceil(r) do
						local d = sqrt(dx * dx + dz * dz) / r
						local b = high(c[1] + dx, c[2] + dz)
						if d < 1 and b then
							local tip = floor(c[4] - long * (1 - d) ^ 1.4 * (0.8 + 0.2 * rand(c[1] + dx, 2, c[2] + dz)))
							if b >= tip then
								fill(c[1] + dx, tip, c[2] + dz, c[1] + dx, b, c[2] + dz, block, { only = "air" })
							end
						end
					end
				end
			end
		end
	end
	return low, high
end

-- Unseen lights over the floor of a cave or hall, so it can be seen without a lamp every few steps.
-- Runs again safely after more building.
function light_cave(t)
	local o = options("light_cave", t, { x1 = REQUIRED, z1 = REQUIRED, x2 = REQUIRED, z2 = REQUIRED, y1 = REQUIRED, y2 = REQUIRED, gap = 9, level = 11, above = 4 })
	box(o)
	local n = 0
	for x = o.x1, o.x2, o.gap do
		for z = o.z1, o.z2, o.gap do
			local open = 0
			for y = o.y1, o.y2 do
				if get(x, y, z) == "air" then
					open += 1
					if open == o.above then
						set(x, y, z, "light[level=" .. o.level .. "]")
						n += 1
					end
				else
					open = 0
				end
			end
		end
	end
	return n
end

-- A classical column with a stepped base, fluted shaft and spreading capital. y is the first block of the base.
function column(t)
	local o = options("column", t, { x = REQUIRED, y = REQUIRED, z = REQUIRED, height = REQUIRED, r = 1.5, block = "quartz_block", trim = "", broken = false, seed = 0 })
	local f = family(type(o.block) == "string" and o.block or "quartz_block")
	local pillar = type(o.block) == "string" and string.gsub(o.block, "_block$", "") .. "_pillar"
	local shaft = pillar and (exists(pillar) and pillar or f.full) or o.block
	local trim = o.trim and family(o.trim).full or f.full
	local w = ceil(o.r)
	local top = o.y + o.height - 1
	fill(o.x - w, o.y, o.z - w, o.x + w, o.y, o.z + w, trim)
	place(shape.cylinder(o.x, o.y + 1, o.z, o.r + 0.4, 1), trim)
	for dx = -w, w do
		for dz = -w, w do
			local d = sqrt(dx * dx + dz * dz)
			if d <= o.r + 0.2 then
				-- Grooves: every other block of the rim stands back.
				local groove = o.r >= 2.4 and d > o.r - 0.8 and (dx + dz) % 2 == 1
				local stop = top - 2
				if o.broken then
					stop = o.y + 2 + floor((o.height - 5) * (0.35 + 0.45 * perlin((o.x + dx) / 2.3 + o.seed, (o.z + dz) / 2.3)))
				end
				if not groove then
					fill(o.x + dx, o.y + 2, o.z + dz, o.x + dx, stop, o.z + dz, shaft)
				end
			end
		end
	end
	if not o.broken then
		place(shape.cylinder(o.x, top - 1, o.z, o.r + 0.5, 1), trim)
		fill(o.x - w - 1, top, o.z - w - 1, o.x + w + 1, top, o.z + w + 1, trim)
	end
end

-- A hanging chain of big links between two points. size is the length of a link.
function chain(t)
	local o = options("chain", t, { from = REQUIRED, to = REQUIRED, sag = "", block = "polished_blackstone", size = 8 })
	local a, b = o.from, o.to
	local long = sqrt((b[1] - a[1]) ^ 2 + (b[2] - a[2]) ^ 2 + (b[3] - a[3]) ^ 2)
	local sag = o.sag or long * 0.12
	local function at_(u)
		return a[1] + (b[1] - a[1]) * u, a[2] + (b[2] - a[2]) * u - sag * 4 * u * (1 - u), a[3] + (b[3] - a[3]) * u
	end
	local n = max(1, floor(long * 1.03 / max(2, o.size * 0.74) + 0.5))
	local half = o.size / 2
	for i = 0, n - 1 do
		local u = (i + 0.5) / n
		local x, y, z = at_(u)
		local x1, y1, z1 = at_(max(0, u - 0.02))
		local x2, y2, z2 = at_(min(1, u + 0.02))
		local dx, dy, dz = x2 - x1, y2 - y1, z2 - z1
		local l = sqrt(dx * dx + dy * dy + dz * dz)
		dx, dy, dz = dx / l, dy / l, dz / l
		-- Across the chain: level for one link, upright for the next.
		local f = sqrt(dx * dx + dz * dz)
		local sx, sy, sz = 1, 0, 0
		if f > 0.05 then
			sx, sy, sz = -dz / f, 0, dx / f
		end
		if i % 2 == 1 then
			sx, sy, sz = dy * sz - dz * sy, dz * sx - dx * sz, dx * sy - dy * sx
		end
		local points = {}
		local wide = max(1, o.size * 0.29)
		for k = 0, 24 do
			local w = k / 24 * 2 * math.pi
			local c, s = math.cos(w) * half, math.sin(w) * wide
			table.insert(points, { x + dx * c + sx * s, y + dy * c + sy * s, z + dz * c + sz * s })
		end
		place(shape.curve(points, max(0.5, o.size * 0.07)), o.block)
	end
end

-- Spots for trees, rocks and plants: spaced apart, in clusters, on suitable ground.
function scatter(t)
	local o = options("scatter", t, {
		x1 = REQUIRED, x2 = REQUIRED, z1 = REQUIRED, z2 = REQUIRED, count = REQUIRED, gap = 4, on = "grass_block", clump = 0.6, scale = 24, flat = 1, above = "", below = "", from = "", avoid = "", keep_clear = true, seed = 0,
	})
	box(o)
	-- What the map keeps for something else.
	local taken = {}
	for name, item in o.keep_clear and map or {} do
		if item.kind ~= "zone" and item.kind ~= "scenery" then
			table.insert(taken, name)
		end
	end
	local function reserved(x, z)
		for _, name in taken do
			if on_map(name, x, z, 1) then
				return true
			end
		end
		return false
	end
	local want = {}
	if o.on then
		for name in string.gmatch(o.on, "[%w_]+") do
			want[name] = true
		end
	end
	local cells, found = {}, {}
	local size = max(o.gap, 1)
	local w, d = o.x2 - o.x1 + 1, o.z2 - o.z1 + 1
	for try = 1, min(o.count * 30, 60000) do
		if #found >= o.count then
			break
		end
		local x, z = floor(o.x1 + rand(try, 1, 0, o.seed) * w), floor(o.z1 + rand(try, 2, 0, o.seed) * d)
		local k = 1 - o.clump + o.clump * (perlin(x / o.scale, z / o.scale, 0, o.seed + 5, 2) ^ 2) * 2
		if rand(try, 3, 0, o.seed) < k then
			local cx, cz, clear = floor(x / size), floor(z / size), true
			for i = -1, 1 do
				for j = -1, 1 do
					for _, p in cells[(cx + i) .. "," .. (cz + j)] or {} do
						if (p.x - x) ^ 2 + (p.z - z) ^ 2 < o.gap ^ 2 then
							clear = false
						end
					end
				end
			end
			if clear and not (o.avoid and o.avoid(x, z)) and not reserved(x, z) then
				local y, name = ground(x, z, o.from and { from = o.from } or nil)
				if y and (next(want) == nil or want[name]) and (not o.above or y >= o.above) and (not o.below or y <= o.below) then
					local level = true
					for _, s in { { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } } do
						local n = ground(x + s[1], z + s[2], o.from and { from = o.from } or nil)
						if not n or abs(n - y) > o.flat then
							level = false
						end
					end
					local here = get(x, y + 1, z)
					if level and not string.find(here, "water") then
						local p = { x = x, y = y + 1, z = z, on = name, i = #found + 1, r = rand(try, 4, 0, o.seed) }
						table.insert(found, p)
						local key = cx .. "," .. cz
						cells[key] = cells[key] or {}
						table.insert(cells[key], p)
					end
				end
			end
		end
	end
	return found
end

-- Breaks up the straight edges of a moat, canal or river that is already there.
function banks(t)
	local o = options("banks", t, {
		points = REQUIRED, width = REQUIRED, y = REQUIRED, wander = 2, walls = 0.45, block = { cobblestone = 3, mossy_cobblestone = 2, stone_bricks = 2, andesite = 1 },
		earth = { grass_block = 4, coarse_dirt = 2, mud = 1, gravel = 1 }, stakes = "", reeds = 0.5, seed = 0,
	})
	local wall, earth = type(o.block) == "table" and mix(o.block) or o.block, type(o.earth) == "table" and mix(o.earth) or o.earth
	local r = o.width / 2
	local reach = r + o.wander + 6
	local lx, lz, hx, hz = math.huge, math.huge, -math.huge, -math.huge
	for _, p in o.points do
		lx, hx, lz, hz = min(lx, p[1]), max(hx, p[1]), min(lz, p[2]), max(hz, p[2])
	end
	-- Distance from the middle line, which side of it, and how far along.
	local function place(x, z)
		local best, side, along, run = math.huge, 1, 0, 0
		for i = 1, #o.points - 1 do
			local a, b = o.points[i], o.points[i + 1]
			local dx, dz = b[1] - a[1], b[2] - a[2]
			local len = max(sqrt(dx * dx + dz * dz), 0.001)
			local k = math.clamp(((x - a[1]) * dx + (z - a[2]) * dz) / (len * len), 0, 1)
			local d = sqrt((x - a[1] - k * dx) ^ 2 + (z - a[2] - k * dz) ^ 2)
			if d < best then
				best, along = d, run + k * len
				side = (x - a[1]) * dz - (z - a[2]) * dx >= 0 and 1 or -1
			end
			run += len
		end
		return best, side, along
	end
	local plain = { grass = true, fern = true, bush = true, flower = true, dandelion = true, poppy = true, daisy = true, lily = true, cane = true, tulip = true, bluet = true, cornflower = true, leaf = true, leaves = true, petals = true, azalea = true, rose = true, peony = true, lilac = true, orchid = true, allium = true, snow = true, vine = true, litter = true }
	local solid = { "grass_block", "dirt", "podzol", "mud", "gravel", "sand", "clay", "moss_block", "stone", "andesite", "diorite", "granite", "tuff", "deepslate", "brick", "calcite", "mycelium" }
	-- Nothing but water, air and small plants above, so bridges, walls and docks are left alone.
	local function open(x, y, z, name)
		local land = false
		for _, word in solid do
			land = land or string.find(name, word) ~= nil
		end
		if not land or y > o.y + 6 or string.find(name, "_stairs") or string.find(name, "_wall") then
			return false
		end
		for h = y + 1, max(y, o.y) + 12 do
			local n = get(x, h, z)
			if n ~= "air" and not string.find(n, "water") then
				local small = false
				for word in plain do
					small = small or string.find(n, word) ~= nil
				end
				if not small then
					return false
				end
			end
		end
		return true
	end
	local cells, built = {}, {}
	for x = floor(lx - reach), ceil(hx + reach) do
		for z = floor(lz - reach), ceil(hz + reach) do
			local d, side, along = place(x, z)
			if d <= reach and d >= r - o.wander - 3 then
				local g, name = ground(x, z)
				if g and open(x, g, z, name) then
					table.insert(cells, { x = x, z = z, d = d, side = side, along = along, g = g })
				else
					built[x .. "," .. z] = true
				end
			end
		end
	end
	local rim = {}
	for _, c in cells do
		-- Leave what a wall or bridge stands on.
		local near = false
		for i = -1, 1 do
			for j = -1, 1 do
				near = near or built[(c.x + i) .. "," .. (c.z + j)] ~= nil
			end
		end
		if near then
			continue
		end
		local s = o.seed + (c.side > 0 and 17 or 53)
		-- Each side alternates between stretches of old wall and stretches where the bank has slid in.
		local walled = perlin(c.along / 13, s, 0, s, 2) < o.walls
		local e = r + (perlin(c.along / 9, s + 40, 0, s + 3, 2) * 2 - 1) * o.wander * (walled and 0.4 or 1.3)
		local off = c.d - e
		if off <= 0 then
			local floor_y = min(c.g, o.y - (off > -1.5 and 1 or off > -3 and 2 or 3))
			if c.g >= o.y then
				fill(c.x, floor_y + 1, c.z, c.x, max(c.g, o.y) + 1, c.z, "air")
			end
			if off > -3 and floor_y >= c.g then
				floor_y = o.y - (off > -1.5 and 1 or 2)
				fill(c.x, c.g, c.z, c.x, floor_y, c.z, rand(c.x, c.z, 2, s) < 0.5 and "gravel" or "mud")
			end
			fill(c.x, floor_y + 1, c.z, c.x, o.y, c.z, "water")
			-- Blocks that fell out of the wall.
			if walled and off > -2.5 and rand(c.x, c.z, 3, s) < 0.12 then
				set(c.x, floor_y + 1, c.z, wall)
			elseif off > -4 and rand(c.x, c.z, 4, s) < o.reeds * 0.25 then
				set(c.x, o.y + 1, c.z, "lily_pad")
			end
		else
			local top
			local land = max(c.g, o.y)
			if walled then
				if off <= 1.6 then
					-- The wall has lost its top here and there.
					top = min(max(land, o.y + 1), o.y + 1 + floor(perlin(c.along / 4, s + 9, 0, s, 1) * 3))
					fill(c.x, min(c.g, o.y - 3), c.z, c.x, top, c.z, wall)
					if rand(c.x, c.z, 5, s) < 0.2 then
						set(c.x, top + 1, c.z, rand(c.x, c.z, 6, s) < 0.6 and "mossy_cobblestone_slab" or "cobblestone_slab")
					end
				elseif c.d < r + 4 and land > o.y then
					top = land
					set(c.x, top, c.z, earth)
				end
			else
				top = min(land, floor(o.y + off * 0.65 + rand(c.x, c.z, 7, s) * 0.5))
				if off < 1 then
					top = o.y
				end
				if top < land or c.d < r + 1.5 then
					fill(c.x, min(c.g, o.y - 3), c.z, c.x, top, c.z, "dirt")
					set(c.x, top, c.z, off < 1.2 and (rand(c.x, c.z, 8, s) < 0.6 and "mud" or "gravel") or earth)
				else
					top = nil
				end
				if off < 1.2 then
					table.insert(rim, { x = c.x, z = c.z, s = s })
				end
			end
			if top and top < c.g then
				fill(c.x, top + 1, c.z, c.x, c.g + 2, c.z, "air")
			end
			if top and top >= land and not walled and off > 1.5 and rand(c.x, c.z, 9, s) < 0.35 then
				set(c.x, top + 1, c.z, "short_grass")
			end
			-- Sharpened stakes along the top of the bank.
			if o.stakes and off > 3 and off <= 4 and floor(c.along) % 2 == 0 then
				local h = 1 + floor(rand(c.x, c.z, 10, s) * 2.6)
				local base = top or land
				fill(c.x, base + 1, c.z, c.x, base + h, c.z, o.stakes)
			end
		end
	end
	for _, c in rim do
		if rand(c.x, c.z, 11, c.s) < o.reeds and perlin(c.x / 6, c.z / 6, 0, c.s, 1) > 0.45 then
			for _, a in { { 1, 0 }, { -1, 0 }, { 0, 1 }, { 0, -1 } } do
				if string.find(get(c.x + a[1], o.y, c.z + a[2]), "water") then
					set(c.x, o.y, c.z, "mud")
					fill(c.x, o.y + 1, c.z, c.x, o.y + 1 + floor(rand(c.x, c.z, 12, c.s) * 3), c.z, "sugar_cane")
					break
				end
			end
		end
	end
end

-- Copies something saved in an asset pack. It is placed by its anchor, usually the middle of its base.
function asset(x, y, z, id, o)
  o = o or {}
  local r = o.facing and asset_turn(id, o.facing) or o.rotate or 0
  at(x, y, z, {rotate=r, mirror=o.mirror}, function() place_asset(id, o.swap) end)
end

-- A player head looking towards facing: a direction such as "south" or "northeast", or degrees.
local TURNS = {north=0, northeast=2, east=4, southeast=6, south=8, southwest=10, west=12, northwest=14}
function head(x, y, z, facing, skin, o)
  local data = skin and {skin=skin}
  if o and o.wall then
    set(x, y, z, "player_wall_head[facing="..facing.."]", data)
  else
    local r = type(facing)=="number" and math.floor((facing/22.5+8)%16+0.5)%16 or TURNS[facing or "south"]
    if not r then error('facing must be a direction such as "south" or degrees', 2) end
    set(x, y, z, "player_head[rotation="..r.."]", data)
  end
end

-- The highest block of a column and its name, roofs and leaves included.
function highest(x, z, from)
	for y = from or 319, -64, -1 do
		local b = get(x, y, z)
		if b ~= "air" then
			return y, b
		end
	end
	return nil
end

function on_map(name, x, z, margin)
	local t = map and map[name] or fail("there is nothing called " .. tostring(name) .. " on the map")
	local function near(d)
		return d < (margin or 0)
	end
	local function line(a, b)
		local dx, dz = b[1] - a[1], b[2] - a[2]
		local l = dx * dx + dz * dz
		local u = l == 0 and 0 or max(0, min(1, ((x - a[1]) * dx + (z - a[2]) * dz) / l))
		return sqrt((x - a[1] - dx * u) ^ 2 + (z - a[2] - dz * u) ^ 2)
	end
	local function rect(x1, z1, x2, z2)
		return max(min(x1, x2) - x, x - max(x1, x2), min(z1, z2) - z, z - max(z1, z2)) - 0.5
	end
	if t.area and near(rect(t.area[1], t.area[2], t.area[3], t.area[4])) then
		return true
	end
	for _, c in t.at or {} do
		if t.size then
			local w, d = (t.size[1] - 1) / 2, (t.size[2] - 1) / 2
			if near(rect(c[1] - w, c[2] - d, c[1] + w, c[2] + d)) then
				return true
			end
		else
			local d = sqrt((x - c[1]) ^ 2 + (z - c[2]) ^ 2)
			if near(max(d - (t.radius or 3), t.inner and t.inner - d or -math.huge)) then
				return true
			end
		end
	end
	local p = t.points or {}
	if t.kind == "path" or t.kind == "clear" or (t.kind == "water" and t.width) then
		for i = 1, #p - 1 do
			if near(line(p[i], p[i + 1]) - (t.width or 3) / 2) then
				return true
			end
		end
	elseif #p > 2 then
		local inside = false
		for i = 1, #p do
			local a, b = p[i], p[i % #p + 1]
			if (margin or 0) > 0 and line(a, b) < margin then
				return true
			end
			if (a[2] > z) ~= (b[2] > z) and x < (b[1] - a[1]) * (z - a[2]) / (b[2] - a[2]) + a[1] then
				inside = not inside
			end
		end
		return inside
	end
	return false
end

-- For models, in pixels ----------------------------------------------------

local function copy(t, more)
	local out = table.clone(t)
	for k, v in more do
		out[k] = v
	end
	return out
end

-- A bar between two points. size is its thickness, or {width, height}.
function beam(t)
	local a, b = t.from, t.to
	if not a or not b then
		fail("beam needs from={x,y,z} and to={x,y,z}")
	end
	local dx, dy, dz = b[1] - a[1], b[2] - a[2], b[3] - a[3]
	local long = math.sqrt(dx * dx + dy * dy + dz * dz)
	if long < 1e-6 then
		fail("beam needs two different points")
	end
	local size = t.size or 1
	local w, h = size, size
	if type(size) == "table" then
		w, h = size[1], size[2]
	end
	local length = long + 2 * (t.extend or 0)
	local turn = { -math.deg(math.atan2(dy, math.sqrt(dx * dx + dz * dz))), math.deg(math.atan2(dx, dz)), t.roll or 0 }
	local x, y, z = (a[1] + b[1]) / 2, (a[2] + b[2]) / 2, (a[3] + b[3]) / 2
	local made = { x = x - w / 2, y = y - h / 2, z = z - length / 2, size = { w, h, length }, rotate = turn }
	part(copy(made, { block = t.block, solid = t.solid, light = t.light, name = t.name }))
end

-- Bars through a list of points {x, y, z, [thickness]}, overlapping at the bends.
function tube(t)
	local p = t.points
	if not p or #p < 2 then
		fail("tube needs at least two points")
	end
	for i = 1, #p - 1 do
		local w = ((p[i][4] or t.size or 1) + (p[i + 1][4] or t.size or 1)) / 2
		beam({ from = p[i], to = p[i + 1], size = w, extend = w * 0.25, block = t.block, solid = t.solid, light = t.light, name = t.name })
	end
end

-- A hoop of straight pieces around a middle. r is the radius to the outside; size is {thickness, depth}. blocks = {...} alternates colours.
function ring(t)
	if not t.r then
		fail("ring needs a radius r")
	end
	local n = t.parts or math.clamp(math.round(t.r * 1.2), 8, 24)
	local thick, depth = 1, 1
	if type(t.size) == "table" then
		thick, depth = t.size[1], t.size[2]
	elseif t.size then
		thick, depth = t.size, t.size
	end
	local axis = t.axis or "z"
	local side = 2 * t.r * math.tan(math.pi / n)
	local face = if axis == "x" then { 0, 90, 0 } elseif axis == "y" then { 90, 0, 0 } else { 0, 0, 0 }
	group({ x = t.x or 0, y = t.y or 0, z = t.z or 0, rotate = face }, function()
		for i = 0, n - 1 do
			group({ rotate = { 0, 0, i * 360 / n } }, function()
				local block = if t.blocks then t.blocks[i % #t.blocks + 1] else t.block
				part({ x = -side / 2, y = t.r - thick, z = -depth / 2, size = { side, thick, depth }, block = block, solid = t.solid, light = t.light, name = t.name })
			end)
		end
	end)
end
